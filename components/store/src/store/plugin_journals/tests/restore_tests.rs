use super::*;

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

async fn choose(host: &Host, keep: Keep, seen: &RestoreState) -> Result<()> {
    restore::repair(&host.store, &host.ledger, &host.floor, keep, seen, WRITES).await
}

async fn refused(host: &Host) -> RestoreState {
    assert!(read(&host.store, &host.ledger).await.is_err());
    assert!(host.there().await.is_err());
    assert!(host.back().await.is_err());
    inspect_restore(&host.store, &host.ledger).await.unwrap()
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
    assert!(seen.main_token.is_none() && seen.main_mark.is_none());
    assert_ne!(seen.home_digest, seen.main_digest);
    assert!(choose(&old, Keep::Main, &seen).await.is_err());
    assert!(
        acknowledge_restore(&old.store, &old.ledger, &old.floor, Keep::Home, &seen)
            .await
            .is_err()
    );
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
    assert!(seen.home_token.is_none() && seen.main_mark.is_some());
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
    let mut wrong = seen.clone();
    wrong.home_digest.push('0');
    assert!(choose(&old, Keep::Main, &wrong).await.is_err());
    let mut wrong = seen.clone();
    wrong.main_token = Some("other".into());
    assert!(choose(&old, Keep::Home, &wrong).await.is_err());
    old.db
        .execute(
            "UPDATE plugin_uninstall_operations SET updated_at_ms=updated_at_ms+1",
            [],
        )
        .unwrap();
    assert!(choose(&old, Keep::Main, &seen).await.is_err());
    let changed = refused(&old).await;
    assert_ne!(seen.main_digest, changed.main_digest);
    old.ledger
        .core::<Tables, _>(WriteClass::Control, |tx| {
            tx.execute(
                "UPDATE core_plugin_journals_pair SET token=lower(hex(randomblob(16)))",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(choose(&old, Keep::Home, &changed).await.is_err());
    let after = refused(&old).await;
    assert_ne!(changed.home_token, after.home_token);
    // Neither version may silently overwrite a conflicting operation.
    for side in [Keep::Main, Keep::Home] {
        assert!(choose(&old, side, &after).await.is_err());
    }
    assert_eq!(refused(&old).await, after);
}

#[tokio::test]
#[ignore = "started by the interrupted restore test"]
async fn restore_child() {
    let Some(dir) = std::env::var_os(DIR) else {
        return;
    };
    let dir = Path::new(&dir);
    let host = restored(dir).await;
    let (side, seen): (Keep, RestoreState) =
        serde_json::from_slice(&std::fs::read(dir.join("review")).unwrap()).unwrap();
    choose(&host, side, &seen).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_choice_resumes_only_the_reviewed_repair() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for keep in [Keep::Home, Keep::Main] {
        for point in [
            "before restore comparison",
            "inside restore decision",
            "after restore decision",
            "inside restore publication",
            "after restore publication",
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
                serde_json::to_vec(&(keep, &seen)).unwrap(),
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
            if point != "after restore publication" {
                refused(&old).await;
                if matches!(
                    point,
                    "after restore decision" | "inside restore publication"
                ) {
                    let other = if keep == Keep::Main {
                        Keep::Home
                    } else {
                        Keep::Main
                    };
                    assert!(choose(&old, other, &seen).await.is_err());
                }
                choose(&old, keep, &seen).await.unwrap();
            }
            old.check(&expected, keep == Keep::Home).await;
            old.back().await.unwrap();
            old.check(&expected, false).await;
        }
    }
}
