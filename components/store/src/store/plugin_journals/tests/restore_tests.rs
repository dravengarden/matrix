use super::*;
use crate::store::ledger_place::choice_tests::{Restored, a_choice_always_works};

const BACKUP: &str = "before.sqlite";

fn backup(host: &Host, dir: &Path) {
    host.db
        .execute("VACUUM INTO ?", [dir.join(BACKUP).to_str().unwrap()])
        .unwrap();
}

async fn restored(dir: &Path) -> Host {
    let mut host = Host::open(dir).await;
    host.store = connect(dir, BACKUP).await;
    host.db = Connection::open(dir.join(BACKUP)).unwrap();
    host
}

async fn choose(host: &Host, keep: Keep, seen: &str) -> Result<()> {
    host.store.settle_plugin_journals(keep, seen).await
}

async fn refused(host: &Host) -> String {
    assert!(read(&host.store, &host.ledger).await.is_err());
    assert!(host.there().await.is_err());
    assert!(host.back().await.is_err());
    let shown = host.store.plugin_journals_doubt().await.unwrap().unwrap();
    shown["accept"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn an_older_main_can_adopt_home_and_return_every_operation() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path()).await;
    host.seed().await;
    backup(&host, dir.path());
    host.store
        .begin_plugin_install(&machine_fixture("later"))
        .await
        .unwrap();
    let expected = read(&host.store, &host.ledger).await.unwrap();
    host.there().await.unwrap();
    drop(host);
    let old = restored(dir.path()).await;
    let seen = refused(&old).await;
    assert!(choose(&old, Keep::Home, "unreviewed").await.is_err());
    assert_eq!(refused(&old).await, seen);
    choose(&old, Keep::Home, &seen).await.unwrap();
    assert_eq!(read(&old.store, &old.ledger).await.unwrap(), expected);
    assert!(choose(&old, Keep::Home, &seen).await.is_err());
    old.back().await.unwrap();
    old.check(&expected, false).await;
    old.there().await.unwrap();
    old.check(&expected, true).await;
}

#[tokio::test]
async fn a_home_without_the_move_can_be_paired_to_newer_main() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path()).await;
    let expected = host.seed().await;
    host.there().await.unwrap();
    drop(host);
    let earlier = tempfile::tempdir().unwrap();
    let mut old = Host::open(earlier.path()).await;
    old.store = connect(dir.path(), "main.sqlite").await;
    old.db = Connection::open(dir.path().join("main.sqlite")).unwrap();
    let seen = refused(&old).await;
    assert!(choose(&old, Keep::Home, &seen).await.is_err());
    choose(&old, Keep::Main, &seen).await.unwrap();
    old.check(&expected, false).await;
    old.there().await.unwrap();
    old.check(&expected, true).await;
    old.back().await.unwrap();
    old.check(&expected, false).await;
}

#[tokio::test]
async fn a_changed_digest_or_witness_refuses_the_choice() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path()).await;
    host.seed().await;
    backup(&host, dir.path());
    host.there().await.unwrap();
    drop(host);
    let old = restored(dir.path()).await;
    let seen = refused(&old).await;
    old.ledger
        .core::<Tables, _>(WriteClass::Control, Rows::finish_for_test)
        .await
        .unwrap();
    let expected = old.ledger.read(|db| Tables::read(db)?.decode()).unwrap();
    assert!(choose(&old, Keep::Main, &seen).await.is_err());
    let changed = refused(&old).await;
    assert_ne!(seen, changed);
    old.ledger
        .core::<Tables, _>(WriteClass::Control, |tx| {
            tx.execute(
                "UPDATE core_plugin_journals_moved SET generation=lower(hex(randomblob(16)))",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(choose(&old, Keep::Home, &changed).await.is_err());
    let after = refused(&old).await;
    assert_ne!(changed, after);
    choose(&old, Keep::Home, &after).await.unwrap();
    old.check(&expected, true).await;
}

#[tokio::test]
async fn reviewed_choice_accepts_either_version_of_the_same_operation() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::open(dir.path()).await;
        let main = host.seed().await;
        backup(&host, dir.path());
        host.there().await.unwrap();
        host.ledger
            .core::<Tables, _>(WriteClass::Control, Rows::finish_for_test)
            .await
            .unwrap();
        let home = read(&host.store, &host.ledger).await.unwrap();
        assert_ne!(main.uninstalls, home.uninstalls);
        assert!(main.uninstalls.keys().eq(home.uninstalls.keys()));
        drop(host);

        let old = restored(dir.path()).await;
        let seen = refused(&old).await;
        let shown = old.store.plugin_journals_doubt().await.unwrap().unwrap();
        for side in ["main", "home"] {
            let lost = shown[side]["loses"].as_array().unwrap();
            assert_eq!(lost.len(), 1);
            assert_eq!(lost[0]["id"], fixture("open").operation_id);
        }
        choose(&old, keep, &seen).await.unwrap();
        let expected = if keep == Keep::Home { &home } else { &main };
        old.check(expected, keep == Keep::Home).await;
        old.back().await.unwrap();
        old.check(expected, false).await;
    }
}

#[tokio::test]
#[ignore = "started by the interrupted restore test"]
async fn restore_child() {
    let Some(dir) = std::env::var_os(DIR) else {
        return;
    };
    let dir = Path::new(&dir);
    let host = restored(dir).await;
    let (home, seen): (bool, String) =
        serde_json::from_slice(&std::fs::read(dir.join("review")).unwrap()).unwrap();
    let side = if home { Keep::Home } else { Keep::Main };
    assert_eq!(refused(&host).await, seen);
    choose(&host, side, &seen).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_choice_resumes_only_the_reviewed_repair() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for (keep, point) in [
        (Keep::Main, "after the choice is noted"),
        (Keep::Main, "before the settled rows"),
        (Keep::Main, "after the settled rows"),
        (Keep::Main, "after the ledger commit"),
        (Keep::Home, "after the choice is noted"),
        (Keep::Home, "after the ledger commit"),
        (Keep::Home, "between the found mark and its guards"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::open(dir.path()).await;
        let expected = host.seed().await;
        backup(&host, dir.path());
        host.there().await.unwrap();
        drop(host);
        let old = restored(dir.path()).await;
        let seen = refused(&old).await;
        std::fs::write(
            dir.path().join("review"),
            serde_json::to_vec(&(keep == Keep::Home, &seen)).unwrap(),
        )
        .unwrap();
        drop(old);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::restore_child"), "--exact", "--ignored"])
            .env(DIR, dir.path())
            .env(KILL_AT, point)
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(9), "{point}");
        let old = restored(dir.path()).await;
        let reviewed = refused(&old).await;
        let shown = old.store.plugin_journals_doubt().await.unwrap().unwrap();
        assert_eq!(shown["last_choice"]["keep"], serde_json::json!(keep));
        choose(&old, keep, &reviewed).await.unwrap();
        old.check(&expected, keep == Keep::Home).await;
        old.back().await.unwrap();
        old.check(&expected, false).await;
    }
}

#[tokio::test]
async fn a_person_can_choose_either_side_after_an_operation_finished() {
    a_choice_always_works(&Restored::<Tables> {
        main: |store| {
            Box::pin(async move {
                store.begin_plugin_uninstall(&fixture("open")).await?;
                Ok(())
            })
        },
        later: Rows::finish_for_test,
        also_reads: &[],
        with: || (),
    })
    .await;
}
