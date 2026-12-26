use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    store::{
        ledger_place::choice_tests::{Restored, a_choice_always_works},
        preferences::faults::KILL_AT,
        session_lineage::purge_list,
    },
};
use std::{os::unix::process::ExitStatusExt as _, path::PathBuf};

const CHILD: &str = "MATRIX_TEST_RETAINED_DIR";
const ACCOUNT: &str = "provider_account_logout:account";

async fn seed(store: &Store) -> Result<()> {
    for (key, value) in [
        ("agent_tools:example", json!({"enabled":false})),
        ("agent_review_effort:example", json!("medium")),
        ("agent_turn_budget:example", json!(9)),
        (
            ACCOUNT,
            json!({"operation_id":"op","targets":[{"machine_id":"m","state":"pending","dispatched":true,"detail":"lost reply"}]}),
        ),
        ("provider_update_failure:m:p:one", json!(10)),
        ("provider_update_failure:m:p:two", json!(11)),
        (DORMANT, json!({"first":12,"second":13})),
        (SINCE, json!(14)),
    ] {
        store.put_setting(key, &value).await?;
    }
    store
        .execute_for_test("UPDATE settings SET revision=7 WHERE key='agent_review_effort:example'")
        .await?;
    Ok(())
}

struct Pair {
    store: Store,
    home: PathBuf,
    floor: PathBuf,
    ledger: Ledger,
}

impl Pair {
    async fn open(dir: &Path) -> Self {
        let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.display());
        let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let ledger =
            Ledger::start(HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap());
        let floor = dir.join("floor");
        std::fs::write(
            &floor,
            json!({"schema":1,"readerSchema":Tables::FORMAT}).to_string(),
        )
        .unwrap();
        Self {
            store,
            home,
            ledger,
            floor,
        }
    }
    async fn there(&self) -> Result<()> {
        move_home(&self.store, &self.home, &self.ledger, &self.floor).await
    }
    async fn locate(&self) -> Result<DomainPlace> {
        locate(&self.store, &self.home, &self.ledger).await
    }
    async fn verify(&self) {
        let settings = read(&self.store).await.unwrap();
        assert_eq!(
            settings.defaults("example"),
            [
                (json!({"enabled":false}), 1),
                (json!("medium"), 7),
                (json!(9), 1)
            ]
        );
        assert_eq!(settings.failed_at("m", "p", "one"), Some(10));
        assert_eq!(settings.failed_at("m", "p", "two"), Some(11));
        assert_eq!(settings.failed_at("n", "p", "one"), None);
        assert_eq!(settings.cutoff().unwrap(), 14);
        let record = settings.logout("account").unwrap();
        assert_eq!(record["targets"][0]["state"], "unconfirmed");
        assert_eq!(record["targets"][0]["detail"], "lost reply");
        assert_eq!(record["operation_id"], "op");
        assert_eq!(settings.dormancy().unwrap()["second"], 13);
    }
}

#[tokio::test]
async fn one_revision_fences_both_sides_of_renames_and_purge_removes_one_clock() {
    let dir = tempfile::tempdir().unwrap();
    let p = Pair::open(dir.path()).await;
    assert!(p.there().await.is_err());
    p.store.moved.write_retained();
    assert!(p.there().await.is_err());
    seed(&p.store).await.unwrap();
    p.there().await.unwrap();
    p.verify().await;
    p.store
        .put_setting("session_review_effort:first", &json!("low"))
        .await
        .unwrap();
    for statement in [
        "INSERT INTO settings(key,value) VALUES('agent_tools:other','{}')",
        "UPDATE settings SET key='agent_tools:other' WHERE key='session_review_effort:first'",
        "UPDATE settings SET key='other' WHERE key='agent_tools:example'",
        "DELETE FROM settings WHERE key='agent_turn_budget:example'",
        "UPDATE settings SET value='20' WHERE key='transcript_anchors.calls_since_admission'",
    ] {
        assert!(
            p.store.execute_for_test(statement).await.is_err(),
            "{statement}"
        );
    }
    p.ledger
        .core::<Tables, _>(WriteClass::Control, |tx| {
            purge_list::forget(tx, "first")?;
            purge_list::forget(tx, "first")
        })
        .await
        .unwrap();
    assert!(
        !read(&p.store)
            .await
            .unwrap()
            .dormancy()
            .unwrap()
            .contains_key("first")
    );
    return_main(&p.store).await.unwrap();
    p.verify().await;
    let rows = Tables::read_main(&p.store).await.unwrap();
    let logout = &rows.iter().find(|r| r.0 == ACCOUNT).unwrap().1;
    assert_eq!(
        serde_json::from_str::<Value>(logout).unwrap()["targets"][0]["state"],
        "unconfirmed"
    );
    assert!(
        !read(&p.store)
            .await
            .unwrap()
            .dormancy()
            .unwrap()
            .contains_key("first")
    );
    p.store
        .put_setting("agent_tools:other", &json!({}))
        .await
        .unwrap();
}

#[tokio::test]
async fn both_restore_choices_preserve_evidence_and_hold_uncertain_logout() {
    a_choice_always_works::<Tables>(&Restored {
        main: |store|Box::pin(seed(store)),
        later: |tx| {
            tx.execute("UPDATE core_retained_settings SET value=? WHERE key=?",params![json!({"operation_id":"op","targets":[{"machine_id":"m","state":"signed_out"}]}).to_string(),ACCOUNT])?;
            Ok(())
        },
        also_reads:&[],
        with:||(),
    }).await;
    let pending = (
        ACCOUNT.to_string(),
        json!({"targets":[{"state":"pending"}]}).to_string(),
        1,
        1,
    );
    let done = (
        ACCOUNT.to_string(),
        json!({"targets":[{"state":"signed_out"}]}).to_string(),
        2,
        2,
    );
    for (a, b) in [(pending.clone(), done.clone()), (done, pending)] {
        let result = Tables::join(vec![a], Some(&vec![b]), &()).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&result[0].1).unwrap()["targets"][0]["state"],
            "unconfirmed"
        );
    }
}

#[tokio::test]
#[ignore = "killed by the crash tests"]
async fn child() {
    let Some(dir) = std::env::var_os(CHILD) else {
        return;
    };
    let p = Pair::open(Path::new(&dir)).await;
    p.store.moved.write_retained();
    if std::env::var("MATRIX_TEST_RETAINED_MODE").unwrap() == "back" {
        p.locate().await.unwrap();
        return_main(&p.store).await.unwrap();
    } else {
        p.there().await.unwrap();
    }
}
fn kill(dir: &Path, mode: &str, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(CHILD, dir)
        .env("MATRIX_TEST_RETAINED_MODE", mode)
        .env(KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{mode} at {point}: {status}");
}

#[tokio::test]
async fn crashes_leave_one_writer_and_never_restart_logout() {
    for returning in [false, true] {
        let points = if returning {
            vec!["before the main commit", "after the main commit"]
        } else {
            vec![
                "before the mark",
                "between the first marks",
                "after the mark",
            ]
        };
        for (point, committed) in points.into_iter().map(|v| (v, false)).chain([
            ("before the ledger commit", false),
            ("after the ledger commit", true),
            ("before the end is noted", true),
            ("between the last marks", true),
            ("after the end is noted", true),
        ]) {
            let dir = tempfile::tempdir().unwrap();
            let p = Pair::open(dir.path()).await;

            seed(&p.store).await.unwrap();
            if returning {
                p.store.moved.write_retained();
                p.there().await.unwrap();
            }
            drop(p);
            kill(dir.path(), if returning { "back" } else { "move" }, point);
            let p = Pair::open(dir.path()).await;
            let place = p.locate().await.unwrap();
            let main = committed == returning;
            assert_eq!(
                place,
                if main {
                    DomainPlace::Main
                } else {
                    DomainPlace::Home
                },
                "{point}"
            );
            p.verify().await;
            p.store.moved.write_retained();
            if main {
                p.there().await.unwrap();
            }
            return_main(&p.store).await.unwrap();
            p.verify().await;
        }
    }
}
