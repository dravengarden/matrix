use super::*;
use crate::store::{
    Keep,
    ledger_place::choice_tests::{Restored, a_choice_always_works},
};
use crate::{
    actor_ledger::{CoreTables, HomeWriter, RecoveryEvidence, Startup, WriteClass},
    store::{
        preferences::faults::KILL_AT,
        supply::{Protocol, dispatch::Dispatch},
    },
};
use ReceiptDomain::{Births, Dispatch as Pi};
use serde_json::json;
use std::{os::unix::process::ExitStatusExt as _, path::PathBuf};

const ACCOUNT: &str = "12345678-1234-1234-1234-123456789abc";
const CHILD: &str = "MATRIX_TEST_RECEIPTS_DIR";

struct Registry;
impl CoreTables for Registry {
    const NAME: &'static str = "account_registry";
    const STEPS:&'static [&'static str]=&["CREATE TABLE core_account_registry_moved(singleton INTEGER PRIMARY KEY, generation TEXT);
    INSERT INTO core_account_registry_moved VALUES(1,'first');
    CREATE TABLE core_account_registry_rows(owner_user_id TEXT PRIMARY KEY,revision INTEGER,value TEXT);"];
}

async fn main_store(dir: &Path) -> Store {
    let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

struct Pair {
    home: PathBuf,
    floor: PathBuf,
    store: Store,
    ledger: Ledger,
}

impl Pair {
    async fn open(dir: &Path) -> Self {
        let store = main_store(dir).await;
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        let ledger =
            Ledger::start(HomeWriter::open(&home, 10, 1024, Startup::Live, evidence).unwrap());
        let floor = dir.join("floor");
        std::fs::write(&floor, r#"{"schema":1,"readerSchema":1034}"#).unwrap();
        Self {
            home,
            floor,
            store,
            ledger,
        }
    }

    async fn registry(&self, enabled: bool, portable: bool) {
        self.ledger.install_core::<Registry>().unwrap();
        self.store
            .set_mark("account_registry", Some("moved:first"))
            .await
            .unwrap();
        let value = json!({"revision":3,"defaults":{},"accounts":[{
            "provider_id":"matrix-pi","id":ACCOUNT,"label":"fixture","enabled":enabled,
            "portable_credentials":portable
        }]});
        self.ledger
            .core::<Registry, _>(WriteClass::Control, move |tx| {
                tx.execute(
                    "INSERT OR REPLACE INTO core_account_registry_rows VALUES('owner',3,?)",
                    [value.to_string()],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn there(&self, domain: ReceiptDomain) -> Result<()> {
        domain
            .move_home(&self.store, &self.home, &self.ledger, &self.floor)
            .await
    }
    async fn locate(&self, domain: ReceiptDomain) -> Result<DomainPlace> {
        domain.locate(&self.store, &self.home, &self.ledger).await
    }
    async fn back(&self, domain: ReceiptDomain) -> Result<()> {
        domain.return_main(&self.store, &self.ledger).await
    }
    async fn keep(&self, op: &str) -> Result<()> {
        self.store.reserve_home_pi_dispatch(request(op)).await
    }
    async fn verify(&self, domain: ReceiptDomain) {
        match domain {
            Pi => assert!(
                self.store
                    .read_shadow_pi_dispatch_reservation("owner", "before")
                    .await
                    .unwrap()
                    .is_some()
            ),
            Births => assert_eq!(
                self.store.creation_receipt("before").await.unwrap(),
                Some(json!({"status":201}))
            ),
        }
    }
    async fn seed(&self) {
        self.registry(true, true).await;
        self.store.execute_for_test("INSERT INTO pi_dispatch_reservations VALUES('owner','before',hex(zeroblob(32)),hex(zeroblob(32)))").await.unwrap();
        assert!(
            self.store
                .claim_creation("before", &json!({"status":201}))
                .await
                .unwrap()
        );
    }
}

fn request(op: &str) -> Dispatch {
    Dispatch {
        provider: "matrix-pi".into(),
        protocol: Protocol::OpenaiChat,
        backend: "pi.openai_chat".into(),
        owner: "owner".into(),
        registry_revision: 3,
        account: ACCOUNT.into(),
        operation: op.into(),
        recipient: "a".repeat(64),
        proof: "b".repeat(64),
    }
}

#[tokio::test]
async fn only_a_current_portable_account_can_consume_a_fresh_operation() {
    let dir = tempfile::tempdir().unwrap();
    let p = Pair::open(dir.path()).await;
    assert!(p.there(Pi).await.is_err());
    assert!(p.there(Births).await.is_err());
    p.store.moved.write_receipts();
    assert!(p.there(Pi).await.is_err());
    p.seed().await;
    p.there(Pi).await.unwrap();
    for statement in [
        "DELETE FROM pi_dispatch_reservations",
        "UPDATE pi_dispatch_reservations SET operation_id='x'",
        "INSERT INTO pi_dispatch_reservations SELECT 'owner','x',recipient_digest,dispatch_digest FROM pi_dispatch_reservations",
    ] {
        assert!(p.store.execute_for_test(statement).await.is_err());
    }
    for provider in [
        "claude-code",
        "claude-deepseek",
        "anthropic",
        "matrix-pi-anthropic",
        "unknown",
    ] {
        let mut req = request("test");
        req.provider = provider.into();
        assert!(p.store.reserve_home_pi_dispatch(req).await.is_err());
    }
    for backend in [
        "pi.anthropic_messages",
        "matrix-pi.anthropic",
        "pi.openai_chat",
    ] {
        let mut req = request("test");
        req.protocol = Protocol::AnthropicMessages;
        req.backend = backend.into();
        assert!(p.store.reserve_home_pi_dispatch(req).await.is_err());
    }
    let mut stale = request("test");
    stale.registry_revision = 4;
    assert!(p.store.reserve_home_pi_dispatch(stale).await.is_err());
    p.store
        .set_mark("account_registry", Some("moved:other"))
        .await
        .unwrap();
    assert!(p.keep("test").await.is_err());
    for (enabled, portable) in [(false, true), (true, false)] {
        p.registry(enabled, portable).await;
        assert!(p.keep("test").await.is_err());
    }
    p.registry(true, true).await;
    assert!(p.keep("before").await.is_err());
    let (a, b) = tokio::join!(p.keep("test"), p.keep("test"));
    assert_ne!(a.is_ok(), b.is_ok());
    let mut changed = request("test");
    changed.recipient = "c".repeat(64);
    assert!(p.store.reserve_home_pi_dispatch(changed).await.is_err());
    let rows = p
        .store
        .read_shadow_pi_dispatch_reservations_for_owner("owner", 10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    p.back(Pi).await.unwrap();
    assert_eq!(Holds::read_main(&p.store).await.unwrap().len(), 2);
    p.there(Pi).await.unwrap();
    assert!(p.keep("test").await.is_err());
}

#[tokio::test]
async fn copy_only_creation_keys_and_recover_the_pending_claim_once() {
    let dir = tempfile::tempdir().unwrap();
    let p = Pair::open(dir.path()).await;
    p.store.moved.write_receipts();
    let pending = json!({"pending":true,"session_id":"not-registered","owner":"owner"});
    p.seed().await;
    assert!(p.store.claim_creation("retry", &pending).await.unwrap());
    p.store
        .execute_for_test("INSERT INTO settings(key,value) VALUES('unrelated','1')")
        .await
        .unwrap();
    p.there(Births).await.unwrap();
    for statement in [
        "INSERT INTO settings(key,value) VALUES('session-create:another','0')",
        "DELETE FROM settings WHERE key GLOB 'session-create:*'",
        "UPDATE settings SET key='ordinary' WHERE key GLOB 'session-create:*'",
        "UPDATE settings SET key='session-create:other' WHERE key='unrelated'",
    ] {
        assert!(p.store.execute_for_test(statement).await.is_err());
    }
    p.store
        .execute_for_test("UPDATE settings SET value='2' WHERE key='unrelated'")
        .await
        .unwrap();
    assert!(p.store.claim_creation("seal", &pending).await.unwrap());
    assert!(
        p.store
            .finish_creation("seal", &json!({}), &json!(1))
            .await
            .is_err()
    );
    p.store
        .finish_creation("seal", &pending, &json!({"status":201}))
        .await
        .unwrap();
    drop(p);
    let p = Pair::open(dir.path()).await;
    assert!(p.store.creation_receipt("retry").await.is_err());
    assert_eq!(p.locate(Births).await.unwrap(), DomainPlace::Home);
    assert!(!p.store.claim_creation("retry", &pending).await.unwrap());
    p.store.recover_home_creations().await.unwrap();
    p.store.recover_home_creations().await.unwrap();
    let before = p.ledger.read(Keys::read).unwrap();
    assert_eq!(before.len(), 3);
    p.back(Births).await.unwrap();
    assert_eq!(Keys::read_main(&p.store).await.unwrap(), before);
    assert_eq!(
        p.store.creation_receipt("retry").await.unwrap(),
        Some(Store::creation_not_started())
    );
    // The Hub setting allowlist intentionally hides unrelated private keys.
    let StorageBackend::Sqlite(db) = &p.store.backend else {
        unreachable!()
    };
    let unrelated: String = sql::query_scalar("SELECT value FROM settings WHERE key='unrelated'")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(unrelated, "2");
    assert!(!p.store.claim_creation("seal", &pending).await.unwrap());
}

#[tokio::test]
async fn an_old_main_is_refused_even_after_an_empty_domain_returns() {
    for domain in [Pi, Births] {
        let dir = tempfile::tempdir().unwrap();
        let p = Pair::open(dir.path()).await;
        p.store.moved.write_receipts();
        p.registry(true, true).await;
        let copy = tempfile::tempdir().unwrap();
        p.store
            .execute_for_test(&format!(
                "VACUUM INTO '{}'",
                copy.path().join("main.sqlite").display()
            ))
            .await
            .unwrap();
        p.there(domain).await.unwrap();
        let second = tempfile::tempdir().unwrap();
        std::fs::copy(
            copy.path().join("main.sqlite"),
            second.path().join("main.sqlite"),
        )
        .unwrap();
        let old = main_store(copy.path()).await;
        assert!(domain.locate(&old, &p.home, &p.ledger).await.is_err());
        p.back(domain).await.unwrap();
        let old = main_store(second.path()).await;
        assert!(domain.locate(&old, &p.home, &p.ledger).await.is_err());
        let shown = domain.doubt(&old).await.unwrap().unwrap();
        assert!(domain.settle(&old, Keep::Main, "stale").await.is_err());
        domain
            .settle(&old, Keep::Main, shown["accept"].as_str().unwrap())
            .await
            .unwrap();
        assert_eq!(
            domain.locate(&old, &p.home, &p.ledger).await.unwrap(),
            DomainPlace::Main
        );
        assert_eq!(p.locate(domain).await.unwrap(), DomainPlace::Main);
    }
}

#[tokio::test]
#[ignore = "killed by the crash tests"]
async fn child() {
    let Some(dir) = std::env::var_os(CHILD) else {
        return;
    };
    let p = Pair::open(Path::new(&dir)).await;
    p.store.moved.write_receipts();
    let mode = std::env::var("MATRIX_TEST_RECEIPTS_MODE").unwrap();
    let domain = if mode.starts_with("birth") {
        Births
    } else {
        Pi
    };
    match mode.split_once('/').unwrap().1 {
        "move" => p.there(domain).await.unwrap(),
        "back" => {
            p.locate(domain).await.unwrap();
            p.back(domain).await.unwrap();
        }
        "reserve" => {
            p.locate(domain).await.unwrap();
            p.keep("lost").await.unwrap();
        }
        _ => unreachable!(),
    }
}

fn kill(dir: &Path, mode: &str, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(CHILD, dir)
        .env("MATRIX_TEST_RECEIPTS_MODE", mode)
        .env(KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{mode} at {point}: {status}");
}

#[tokio::test]
async fn killing_after_commit_never_releases_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let p = Pair::open(dir.path()).await;
    p.store.moved.write_receipts();
    p.seed().await;
    p.there(Pi).await.unwrap();
    drop(p);
    kill(dir.path(), "pi/reserve", "after dispatch reservation");
    let p = Pair::open(dir.path()).await;
    p.locate(Pi).await.unwrap();
    assert!(p.keep("lost").await.is_err());
    assert!(
        p.store
            .read_shadow_pi_dispatch_reservation("owner", "lost")
            .await
            .unwrap()
            .is_some()
    );
    p.keep("other").await.unwrap();
}

#[tokio::test]
async fn crash_at_each_move_and_return_step_keeps_one_owner() {
    for (domain, name) in [(Pi, "pi"), (Births, "birth")] {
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
                p.seed().await;
                if returning {
                    p.store.moved.write_receipts();
                    p.there(domain).await.unwrap();
                }
                drop(p);
                let mode = if returning { "back" } else { "move" };
                kill(dir.path(), &format!("{name}/{mode}"), point);
                let p = Pair::open(dir.path()).await;
                let expected = if committed == returning {
                    DomainPlace::Main
                } else {
                    DomainPlace::Home
                };
                assert_eq!(p.locate(domain).await.unwrap(), expected, "{point}");
                p.verify(domain).await;
            }
        }
    }
}

#[tokio::test]
async fn an_empty_ledger_of_another_move_does_not_clear_a_moving_mark() {
    for (domain, name) in [(Pi, "pi"), (Births, "birth")] {
        let mut dirs = Vec::new();
        for _ in 0..2 {
            let dir = tempfile::tempdir().unwrap();
            let p = Pair::open(dir.path()).await;
            p.seed().await;
            drop(p);
            kill(dir.path(), &format!("{name}/move"), "after the mark");
            dirs.push(dir);
        }
        let main = main_store(dirs[0].path()).await;
        let wrong = Pair::open(dirs[1].path()).await;
        assert!(
            domain
                .locate(&main, &wrong.home, &wrong.ledger)
                .await
                .is_err()
        );
        let right = Pair::open(dirs[0].path()).await;
        assert_eq!(right.locate(domain).await.unwrap(), DomainPlace::Main);
        right.verify(domain).await;
    }
}

#[tokio::test]
async fn choices_keep_spent_creation_keys_and_do_not_copy_responses() {
    a_choice_always_works(&Restored::<Keys> {
        main: |store| {
            Box::pin(async move {
                store
                    .claim_creation("pending", &json!({"pending":true}))
                    .await?;
                Ok(())
            })
        },
        later: |tx| {
            tx.execute(
                "UPDATE core_birth_receipts SET value=?,revision=revision+1",
                [json!({"status":201,"body":"private answer"}).to_string()],
            )?;
            Ok(())
        },
        also_reads: &[],
        with: || (),
    })
    .await;
    let before = vec![("key".into(), json!({"pending":true}).to_string(), 1, 2)];
    let after = vec![(
        "key".into(),
        json!({"status":201,"body":"private answer"}).to_string(),
        2,
        3,
    )];
    assert_eq!(Keys::join(before, Some(&after), &()).unwrap(), after);
    assert!(
        !Keys::copy(&after)
            .unwrap()
            .to_string()
            .contains("private answer")
    );
}

#[tokio::test]
async fn choices_keep_dispatch_holds_from_both_sides() {
    a_choice_always_works(&Restored::<Holds>{
        main:|store|Box::pin(async move{
            let ledger=Holds::place(store).opened().unwrap();
            ledger.install_core::<Registry>()?;
            store.set_mark("account_registry",Some("moved:first")).await?;
            store.execute_for_test("INSERT INTO pi_dispatch_reservations VALUES('owner','one',hex(zeroblob(32)),hex(zeroblob(32)))").await
        }),
        later:|tx|{
            tx.execute("INSERT INTO core_dispatch_holds VALUES('owner','two',hex(zeroblob(32)),hex(zeroblob(32)))",[])?;
            Ok(())
        },
        also_reads:&[],
        with:||(),
    }).await;
    let row = |op: &str| {
        (
            "owner".into(),
            op.to_owned(),
            "a".repeat(64),
            "b".repeat(64),
        )
    };
    let both = Holds::join(vec![row("one")], Some(&vec![row("two")]), &()).unwrap();
    assert_eq!(both, vec![row("one"), row("two")]);
    assert!(
        !Holds::copy(&both)
            .unwrap()
            .to_string()
            .contains(&"b".repeat(64))
    );
}
