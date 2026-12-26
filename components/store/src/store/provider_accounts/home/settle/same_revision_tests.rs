use super::{Domain, REGISTRIES, Result, Rows, Settle, Tables, Value, json};
use crate::store::provider_accounts::{Change, Receipt, Registry, revocation};
use crate::{
    account_controls::AccountState,
    actor_ledger::WriteClass,
    store::{
        Keep, Store,
        account_controls::StateChange,
        ledger_place::choice_tests::{back_up, move_out, put_back, start},
        preferences::faults::KILL_AT,
    },
};
use std::{
    fs,
    os::unix::{fs::PermissionsExt as _, process::ExitStatusExt as _},
    path::Path,
    process::Command,
};

const ROOT: &str = "MATRIX_TEST_REGISTRY_CHOICE_DIR";

fn document(home: bool) -> Value {
    let label = if home { "Second" } else { "First" };
    json!({"revision":7,"accounts":[
        {"id":"a","provider_id":"test","label":label,"enabled":true,
         "identity_fingerprint":"private-identity",
         "portable_credentials":home,"browser_enabled":true},
        {"id":"b","label":"Paused","enabled":home},
        {"id":"c","label":"Closing","enabled":!home,"revoking":home},
        {"id":"d","label":"Other","enabled":home,"revoking":!home},
        {"id":"e","label":"Disabled","enabled":!home},
        {"id":if home {"f"} else {"g"},"label":"One side","enabled":true}
    ],"defaults":{"test":if home {"b"} else {"c"}}})
}

async fn restored(dir: &Path, home_hold: bool) -> Result<(Rows, Rows)> {
    let (store, ledger) = start::<Tables>(dir).await;
    store
        .execute_for_test(&format!(
            "INSERT INTO provider_account_registries VALUES('owner',7,'{}')",
            document(false)
        ))
        .await?;
    if home_hold {
        let home = dir.join("home");
        store.locate_holds(Some(home.clone())).await?;
        store.connect_holds(&ledger).await?;
        let floor =
            crate::store::account_controls::test_home::floor(dir, crate::ledger_format::HOLDS);
        store.move_holds(&home, &ledger, &floor).await?;
    }
    store
        .set_account_state(&StateChange {
            account_id: "a",
            owner_user_id: "owner",
            provider_id: "test",
            state: AccountState::Blocked,
            reason: "owner",
            until_ms: None,
            expected_revision: None,
            fence: None,
            now_ms: 10,
        })
        .await?
        .unwrap();
    let main = Tables::read_main(&store).await?;
    let backup = dir.join("before.sqlite");
    back_up(&store, &backup).await;
    move_out::<Tables>(dir, &store, &ledger).await;
    let home = ledger
        .core::<Tables, _>(WriteClass::Control, |tx| {
            tx.execute(
                "UPDATE core_account_registry_rows SET value=? WHERE owner_user_id='owner'",
                [document(true).to_string()],
            )?;
            Tables::read(tx)
        })
        .await?;
    drop((store, ledger));
    put_back(&backup, &dir.join("main.sqlite"));
    Ok((main, home))
}

async fn choose(store: &Store, keep: Keep) -> Result<()> {
    let shown = store.doubt::<Tables>(&()).await?.unwrap();
    let token = shown["accept"].as_str().unwrap();
    assert!(store.settle::<Tables>(keep, "stale", &()).await.is_err());
    store.settle::<Tables>(keep, token, &()).await
}

#[tokio::test]
#[ignore = "run in a separate process at each choice boundary"]
async fn registry_choice_child() -> Result<()> {
    let Some(root) = std::env::var_os(ROOT) else {
        return Ok(());
    };
    let dir = Path::new(&root);
    let (store, _ledger) = start::<Tables>(dir).await;
    let keep = if dir.join("choose-home").exists() {
        Keep::Home
    } else {
        Keep::Main
    };
    choose(&store, keep).await
}

fn kill(dir: &Path, keep: Keep, point: &str) -> Result<()> {
    if keep == Keep::Home {
        fs::write(dir.join("choose-home"), [])?;
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = Command::new(std::env::current_exe()?)
        .args([
            &format!("{module}::registry_choice_child"),
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(ROOT, dir)
        .env(KILL_AT, point)
        .status()?;
    assert_eq!(status.signal(), Some(9), "{keep:?} {point}: {status}");
    Ok(())
}

fn verify_preview(shown: &Value) {
    let text = shown.to_string();
    assert!(!text.contains("private-"));
    for side in ["main", "home"] {
        assert!(shown[side].get("refused").is_none());
        let preview = shown[side]["loses"].to_string();
        for label in [
            "First",
            "Second",
            "Paused",
            "Closing",
            "One side",
            "label",
            "enabled",
            "revoking",
            "membership",
            "defaults",
        ] {
            assert!(preview.contains(label), "{side} {label}");
        }
    }
}

fn verify_result(rows: &Rows, keep: Keep) -> Result<()> {
    let row = &rows[REGISTRIES][0];
    let doc = super::parse(row)?;
    assert_eq!(row[1], 8);
    assert_eq!(doc["revision"], 8);
    assert_eq!(doc["defaults"], document(keep == Keep::Home)["defaults"]);
    let accounts = doc["accounts"].as_array().unwrap();
    assert_eq!(
        accounts[0]["label"],
        if keep == Keep::Main {
            "First"
        } else {
            "Second"
        }
    );
    assert_eq!(accounts[0]["portable_credentials"], true);
    assert_eq!(accounts[0]["browser_enabled"], true);
    assert_eq!(accounts[0]["admission_revision"], 8);
    assert_eq!(accounts[0]["enabled"], true);
    assert!(
        accounts[1..]
            .iter()
            .all(|account| account["enabled"] == false)
    );
    assert_eq!(accounts[2]["revoking"], true);
    assert_eq!(accounts[3]["revoking"], true);
    Ok(())
}

async fn exercise(keep: Keep, point: Option<&str>) -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    let (main, home) = restored(dir, point.is_none()).await?;
    if let Some(point) = point {
        kill(dir, keep, point)?;
    }
    let (store, ledger) = start::<Tables>(dir).await;
    if point.is_none() || point == Some("after the private choice copy") {
        verify_preview(&store.doubt::<Tables>(&()).await?.unwrap());
    }
    let original = store.last_choice::<Tables>().await?;
    if point != Some("after the final choice mark") {
        assert!(store.stay::<Tables>().await.is_err());
        choose(&store, keep).await?;
    }
    let choice = original.or(store.last_choice::<Tables>().await?).unwrap();
    assert_eq!(choice["keep"], json!(keep));
    let path = Path::new(choice["both_sides"].as_str().unwrap());
    assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
    let copy: Value = serde_json::from_slice(&fs::read(path)?)?;
    assert_eq!(copy["main"], Tables::copy(&main)?);
    assert_eq!(copy["home"], Tables::copy(&home)?);
    drop((store, ledger));
    let (store, ledger) = start::<Tables>(dir).await;
    store.locate_holds(Some(dir.join("home"))).await?;
    store.connect_holds(&ledger).await?;
    assert!(store.doubt::<Tables>(&()).await?.is_none());
    assert_eq!(
        store.account_control("a").await?.unwrap().state,
        AccountState::Blocked
    );
    let result = match keep {
        Keep::Main => Tables::read_main(&store).await?,
        Keep::Home => store.rows_in_ledger::<Tables>().await?.unwrap(),
    };
    verify_result(&result, keep)
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_same_revision_choice_preserves_denials_and_both_snapshots() -> Result<()> {
    for keep in [Keep::Main, Keep::Home] {
        exercise(keep, None).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_same_revision_kills_at_every_choice_boundary() -> Result<()> {
    for keep in [Keep::Main, Keep::Home] {
        for point in [
            "between the found mark and its guards",
            "after the found mark",
            "after the private choice copy",
            "inside registry clear",
            "after the choice is noted",
            "after the ledger commit",
            "after the final choice mark",
        ] {
            exercise(keep, Some(point)).await?;
        }
    }
    for point in [
        "inside registry replacement",
        "before the settled rows",
        "after the settled rows",
    ] {
        exercise(Keep::Main, Some(point)).await?;
    }
    exercise(Keep::Home, Some("before the chosen ledger rows")).await?;
    exercise(Keep::Home, Some("inside registry import")).await
}

#[test]
fn registry_same_revision_keeps_revoked_metadata_and_excludes_untrusted_fields() -> Result<()> {
    let side = |home: bool| -> Rows {
        let mut rows: Rows = super::TABLES
            .iter()
            .map(|t| (t.name.into(), Vec::new()))
            .collect();
        let state = if home { "revoked" } else { "ready" };
        let mut doc = document(home);
        doc["accounts"][0]["identity_fingerprint"] =
            json!(if home { "private-home" } else { "private-main" });
        doc["accounts"][0]["private-key"] =
            json!(if home { "private-value" } else { "private-old" });
        rows.insert(
            REGISTRIES.into(),
            vec![vec![json!("owner"), json!(7), json!(doc.to_string())]],
        );
        rows.insert(
            "account_metadata".into(),
            vec![vec![
                json!("owner"),
                json!("a"),
                json!("test"),
                json!("subscription"),
                json!("schema"),
                json!("portable"),
                json!(state),
                json!(1),
                json!("test"),
                Value::Null,
                Value::Null,
            ]],
        );
        rows
    };
    let (main, home) = (side(false), side(true));
    for (selected, other) in [(&main, &home), (&home, &main)] {
        let joined = Tables::join(selected.clone(), Some(other), &())?;
        let doc = super::parse(&joined[REGISTRIES][0])?;
        assert_eq!(doc["accounts"][0]["enabled"], false);
        assert_eq!(doc["accounts"][0]["revoking"], true);
        assert_eq!(joined["account_metadata"][0][6], "revoked");
        assert!(
            Tables::loses(&joined, &[&main, &home])
                .to_string()
                .contains("identity_fingerprint")
        );
        assert!(Tables::copy(selected).is_err());
        assert!(
            !Tables::loses(&joined, &[&main, &home])
                .to_string()
                .contains("private-")
        );
        assert_eq!(Tables::join(joined.clone(), Some(other), &())?, joined);
    }
    Ok(())
}

pub(super) fn named_registry() -> Registry {
    let mut registry = Registry::default();
    registry
        .apply(&Change::Create {
            provider_id: "codex".into(),
            label: "Sample".into(),
        })
        .unwrap();
    registry
}

pub(super) fn snapshot(registry: &Registry) -> Result<Rows> {
    let mut rows: Rows = super::TABLES
        .iter()
        .map(|t| (t.name.into(), Vec::new()))
        .collect();
    rows.insert(
        REGISTRIES.into(),
        vec![vec![
            json!("owner"),
            json!(registry.revision),
            json!(serde_json::to_string(registry)?),
        ]],
    );
    Ok(rows)
}

pub(super) fn lifecycle(rows: &mut Rows, registry: &Registry, state: &str) {
    rows.insert(
        "account_metadata".into(),
        vec![vec![
            json!("owner"),
            json!(registry.accounts[0].id),
            json!("codex"),
            json!("subscription"),
            json!("schema"),
            json!("portable"),
            json!(state),
            json!(1),
            json!("test"),
            Value::Null,
            Value::Null,
        ]],
    );
}

#[tokio::test]
async fn registry_review_one_sided_revocation_can_record_cleanup() -> Result<()> {
    for state in ["registry", "revoking", "revoked"] {
        let mut registry = named_registry();
        let account = &mut registry.accounts[0];
        account.portable_credentials = true;
        account.revoking = state == "registry";
        account.enabled = !account.revoking;
        let receipt = Receipt {
            account_id: account.id.clone(),
            registry: registry.clone(),
            revocation: Some(revocation::Plan {
                logins: vec![],
                grants: vec![],
                sessions: vec![],
                browsers: vec![],
                portable_credentials: true,
            }),
            ..Receipt::default()
        };
        let mut home = snapshot(&registry)?;
        if state != "registry" {
            lifecycle(&mut home, &registry, state);
        }
        home.insert(
            "provider_account_operations".into(),
            vec![vec![
                json!("owner"),
                json!("revoke"),
                json!("hash"),
                json!(serde_json::to_string(&receipt)?),
            ]],
        );
        let main = snapshot(&Registry {
            revision: registry.revision,
            ..Registry::default()
        })?;
        for (selected, other) in [(&main, &home), (&home, &main)] {
            let joined = Tables::join(selected.clone(), Some(other), &())?;
            let dir = tempfile::tempdir()?;
            let (store, _ledger) = start::<Tables>(dir.path()).await;
            let mut tx = store.sqlite().pool.begin().await?;
            Tables::change_main(&mut tx, &joined).await?;
            tx.commit().await?;
            // Exercise the real account_not_revoking guard with fake evidence only.
            store
                .record_portable_local_wipe("owner", "revoke", 1)
                .await?;
            let result = store.provider_accounts("owner").await?;
            let restored = &result.accounts[0];
            assert_eq!(restored.id, receipt.account_id);
            assert!(restored.revoking && !restored.enabled && restored.portable_credentials);
        }
    }
    Ok(())
}

#[test]
fn registry_review_default_never_falls_back() -> Result<()> {
    let mut chosen = named_registry();
    chosen
        .defaults
        .insert("codex".into(), chosen.accounts[0].id.clone());
    for missing in [false, true] {
        let mut other = chosen.clone();
        other.defaults.clear();
        other.accounts[0].enabled = false;
        if missing {
            other.accounts.clear();
        }
        let result = Tables::join(snapshot(&chosen)?, Some(&snapshot(&other)?), &())?;
        let registry: Registry = serde_json::from_value(super::parse(&result[REGISTRIES][0])?)?;
        assert_eq!(
            registry.resolve_in_scope("codex", &[], None),
            Err("account_unavailable")
        );
        assert_eq!(registry.defaults, chosen.defaults);
    }
    Ok(())
}

#[test]
fn registry_review_lifecycle_denies_even_when_only_portable_marks_differ() -> Result<()> {
    for portable in [false, true] {
        let mut registry = named_registry();
        let main = snapshot(&registry)?;
        registry.accounts[0].portable_credentials = portable;
        let mut home = snapshot(&registry)?;
        lifecycle(&mut home, &registry, "revoked");
        for (selected, other) in [(&main, &home), (&home, &main)] {
            let joined = Tables::join(selected.clone(), Some(other), &())?;
            let restored: Registry = serde_json::from_value(super::parse(&joined[REGISTRIES][0])?)?;
            assert_eq!(restored.revision, registry.revision + 1);
            let account = &restored.accounts[0];
            assert!(account.revoking && !account.enabled);
            assert_eq!(account.portable_credentials, portable);
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_review_opposite_choice_after_commit_shows_newer_source() -> Result<()> {
    for (first, second, point, source) in [
        (Keep::Main, Keep::Home, "after the settled rows", "main"),
        (Keep::Home, Keep::Main, "after the ledger commit", "home"),
    ] {
        let dir = tempfile::tempdir()?;
        restored(dir.path(), false).await?;
        kill(dir.path(), first, point)?;
        let (store, _ledger) = start::<Tables>(dir.path()).await;
        let shown = store.doubt::<Tables>(&()).await?.unwrap();
        assert!(!shown.to_string().contains("private-"));
        for side in ["main", "home"] {
            let diff = shown[side]["loses"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["registry_source"] == source)
                .expect("preview names the newer registry");
            assert_eq!(
                diff["main_revision"],
                if first == Keep::Main { 8 } else { 7 }
            );
            assert_eq!(
                diff["home_revision"],
                if first == Keep::Home { 8 } else { 7 }
            );
            assert!(diff["accounts"].as_array().unwrap().iter().any(|entry| {
                entry["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|field| field == "label")
            }));
        }
        choose(&store, second).await?;
        assert_eq!(
            store.last_choice::<Tables>().await?.unwrap()["keep"],
            json!(second)
        );
        let rows = match second {
            Keep::Main => Tables::read_main(&store).await?,
            Keep::Home => store.rows_in_ledger::<Tables>().await?.unwrap(),
        };
        verify_result(&rows, first)?;
    }
    Ok(())
}
