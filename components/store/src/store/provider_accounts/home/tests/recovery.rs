//! One registry transaction spans identities, browser state and operations.
use super::*;
use crate::store::{
    DomainPlace, Keep,
    ledger_place::choice_tests::{back_up, put_back},
    preferences::faults::KILL_AT,
};
use std::{os::unix::process::ExitStatusExt as _, path::Path, process::Command};

const DIR: &str = "MATRIX_TEST_REGISTRY_DIR";
const CANCELLED: &str = r#"{ "cancel_requested":true, "native_binding_revision":7,"request_id":"request","provider_id":"test","input":{"account_id":"default","machine_id":"machine","provider_version":"1","generation_digest":"generation","method":"test"} }"#;

async fn populate(store: &Store) -> Result<Rows> {
    let mut rows = related_rows("id", 1);
    for (name, row) in [
        (
            "identities",
            json!(["o", "parent", "v", null, "other", "other", 1]),
        ),
        ("identity_links", json!(["o", "id", "parent", "v"])),
        (
            "identity_link_operations",
            json!([
                "o",
                "link",
                "actor",
                r#"{"revocation_operation_id":"stop","account_id":"default","member":"id","primary":"parent","unlink":true}"#,
                "id",
                "parent",
                "committed"
            ]),
        ),
        ("quota_pools", json!(["o", "pool", "ent", "meter", 1])),
        (
            "quota_observation_pools",
            json!(["o", "pool", "meter", 1, "verified"]),
        ),
        (
            "browser_pending_navigations",
            json!(["nav", "o", "key", "machine", "id", 1, 1, 1]),
        ),
        ("provider_legacy_browsers", json!(["o", "card"])),
        (
            "provider_account_operations",
            json!([
                "o",
                "stop",
                "hash",
                r#"{ "registry":{"revision":1,"accounts":[],"defaults":{}}, "account_id":"default" }"#
            ]),
        ),
        (
            "provider_account_stops",
            json!([
                "o",
                "stop",
                "session",
                r#"{"account_id":"default","session_id":"session","machine_id":"test","recipient_fingerprint":"omitted"}"#
            ]),
        ),
        (
            "provider_account_agent_stops",
            json!([
                "o",
                "stop",
                "session",
                i32::MAX,
                r#"{"kind":"current","evidence":{"account_id":"default","session_id":"session","machine_id":"test","recipient_fingerprint":"omitted"}}"#
            ]),
        ),
        (
            "provider_account_grants",
            json!([
                "o",
                "grant",
                "hash",
                r#"{"operation_id":"grant","account_id":"default","provider_id":"test","machine_id":"machine","recipient_fingerprint":"omitted","candidate_fingerprint":"omitted","identity_fingerprint":"omitted","expected_generation":1,"registry_revision":1,"phase":{"state":"cancelled"}}"#
            ]),
        ),
        ("provider_grant_routes", json!(["commitment", "o", "grant"])),
        (
            "provider_login_operations",
            json!([
                "o",
                "login",
                "hash",
                "request",
                r#"{"cancel_requested":false,"request_id":"request","provider_id":"test","input":{"account_id":"default","machine_id":"machine","provider_version":"1","generation_digest":"generation","method":"test"}}"#
            ]),
        ),
        (
            "provider_native_generations",
            json!(["o", "shared", "machine", 1]),
        ),
        (
            "provider_native_login_renewals",
            json!([
                "o", "shared", "machine", 1, "request", "failed", 1, 1, 0, 0, 0
            ]),
        ),
    ] {
        rows.get_mut(name)
            .unwrap()
            .push(row.as_array().unwrap().clone());
    }
    assert_eq!(rows.len(), 23);
    assert!(rows.values().all(|group| !group.is_empty()));
    let mut tx = store.sqlite().pool.begin().await?;
    transfer::replace(&mut tx, &rows).await?;
    tx.commit().await?;
    Ok(rows)
}

async fn progress(store: &Store) -> Result<Rows> {
    let handle = handle::Handle::acquire(store).await?;
    handle.write(async { bail!("expected Home") }, |tx| {
        tx.execute("UPDATE core_account_registry_rows SET revision=2,value=?",
            [r#"{"revision":2,"accounts":[{"id":"shared","enabled":false,"revoking":true}]}"#])?;
        tx.execute("UPDATE core_account_registry_account_metadata SET credential_lifecycle='revoking'", [])?;
        tx.execute("UPDATE core_account_registry_provider_browser_shares SET revision=2,deleting_ms=17", [])?;
        tx.execute("UPDATE core_account_registry_provider_login_operations SET value=?", [CANCELLED])?;
        Tables::read(tx)
    }).await
}

async fn current(store: &Store) -> Result<Rows> {
    handle::Handle::acquire(store)
        .await?
        .read(Tables::read_main(store), Tables::read)
        .await
}

fn kill(root: &Path, point: &str) -> Result<()> {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = Command::new(std::env::current_exe()?)
        .args([
            &format!("{module}::registry_child"),
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(DIR, root)
        .env(KILL_AT, point)
        .status()?;
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
    Ok(())
}

async fn settle(store: &Store, keep: Keep) -> Result<()> {
    let shown = store.account_registry_doubt().await?.unwrap();
    store
        .settle_account_registry(keep, shown["accept"].as_str().unwrap())
        .await
}

#[tokio::test]
#[ignore = "subprocess for registry_whole_domain_recovery"]
async fn registry_child() -> Result<()> {
    let Some(dir) = std::env::var_os(DIR) else {
        return Ok(());
    };
    let root = Path::new(&dir);
    let (store, ledger) = start::<Tables>(root).await;
    match store.place_of::<Tables>().await {
        DomainPlace::Main => move_out::<Tables>(root, &store, &ledger).await,
        DomainPlace::Home => store.return_domain::<Tables>(&ledger).await?,
        DomainPlace::Lost => {
            settle(
                &store,
                if root.join("keep-main").exists() {
                    Keep::Main
                } else {
                    Keep::Home
                },
            )
            .await?;
        }
        DomainPlace::Unreadable => panic!("unreadable registry"),
    }
    bail!("registry transfer did not stop")
}

async fn interrupted_move(point: &str, back: bool, committed: bool) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (store, ledger) = start::<Tables>(root).await;
    let mut expected = populate(&store).await?;
    if back {
        move_out::<Tables>(root, &store, &ledger).await;
        assert_eq!(current(&store).await?, expected);
        expected = progress(&store).await?;
    }
    drop((store, ledger));
    kill(root, point)?;
    let (store, ledger) = start::<Tables>(root).await;
    let place = store.place_of::<Tables>().await;
    assert_eq!(
        place,
        if committed == back {
            DomainPlace::Main
        } else {
            DomainPlace::Home
        },
        "{point}"
    );
    assert_eq!(current(&store).await?, expected, "{point}");
    if place == DomainPlace::Main {
        move_out::<Tables>(root, &store, &ledger).await;
    }
    assert_eq!(current(&store).await?, expected);
    store.return_domain::<Tables>(&ledger).await?;
    assert_eq!(Tables::read_main(&store).await?, expected);
    Ok(())
}

async fn interrupted_choice(point: &str, keep: Keep) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (store, ledger) = start::<Tables>(root).await;
    let old = populate(&store).await?;
    let backup = root.join("before.sqlite");
    back_up(&store, &backup).await;
    move_out::<Tables>(root, &store, &ledger).await;
    let expected = progress(&store).await?;
    assert_ne!(old, expected);
    drop((store, ledger));
    put_back(&backup, &root.join("main.sqlite"));
    if keep == Keep::Main {
        std::fs::write(root.join("keep-main"), [])?;
    }
    kill(root, point)?;
    let (store, ledger) = start::<Tables>(root).await;
    assert!(current(&store).await.is_err());
    assert!(
        store
            .execute_for_test("DELETE FROM provider_login_operations")
            .await
            .is_err()
    );
    settle(&store, keep).await?;
    drop((store, ledger));
    let (store, ledger) = start::<Tables>(root).await;
    assert_eq!(current(&store).await?, expected, "{point}");
    assert_eq!(expected["provider_login_operations"][0][4], CANCELLED);
    if keep == Keep::Home {
        store.return_domain::<Tables>(&ledger).await?;
    }
    assert_eq!(Tables::read_main(&store).await?, expected);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_whole_domain_recovery() -> Result<()> {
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
                ("inside registry replacement", false),
                ("after the main commit", false),
                ("inside registry clear", false),
            ]);
        } else {
            points.extend([
                ("before the mark", false),
                ("after the mark", false),
                ("inside registry import", false),
            ]);
        }
        for (point, committed) in points {
            Box::pin(interrupted_move(point, back, committed)).await?;
        }
    }
    for keep in [Keep::Main, Keep::Home] {
        let mut points = vec![
            "between the found mark and its guards",
            "after the found mark",
            "after the choice is noted",
            "after the ledger commit",
        ];
        if keep == Keep::Main {
            points.extend(["before the settled rows", "after the settled rows"]);
        }
        for point in points {
            Box::pin(interrupted_choice(point, keep)).await?;
        }
    }
    Ok(())
}
