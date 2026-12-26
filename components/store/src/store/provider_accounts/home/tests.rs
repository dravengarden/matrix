mod recovery;

use super::*;
use crate::store::{
    ledger_place::{
        choice_tests::{Restored, a_choice_always_works, move_out, start},
        copies,
    },
    supply::home::Supply,
};
use serde_json::json;
use std::os::unix::fs::PermissionsExt as _;

const OP: &str = r#"INSERT INTO provider_account_operations VALUES('owner','stop','hash','{ "registry":{"revision":1,"accounts":[],"defaults":{}}, "account_id":"default", "revocation_completed":true }')"#;
const STOP: &str = r#"INSERT INTO provider_account_agent_stops VALUES('owner','stop','session-test',2147483647,'{"kind":"current","evidence":{"account_id":"default","session_id":"session-test","machine_id":"test","recipient_fingerprint":"omitted"}}')"#;

async fn seed(store: &Store) -> Result<()> {
    store.execute_for_test(OP).await?;
    store.execute_for_test(STOP).await?;
    store
        .execute_for_test(
            "INSERT INTO provider_native_generations VALUES('owner','account','machine',1)",
        )
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_uses_shared_choice_and_survives_interrupted_settlement() {
    Box::pin(a_choice_always_works(&Restored::<Tables> {
        main: |store| Box::pin(seed(store)),
        later: |tx| {
            tx.execute(
                "UPDATE core_account_registry_provider_native_generations SET generation=2",
                [],
            )?;
            Ok(())
        },
        also_reads: &[],
        with: || (),
    }))
    .await;
}

async fn registry_mark(store: &Store) -> String {
    assert_eq!(Tables::NAME, "account_registry");
    let handle = handle::Handle::acquire(store).await.unwrap();
    let generation: String = handle
        .read(async { bail!("expected Home") }, |db| {
            Ok(db.query_row(
                "SELECT generation FROM core_account_registry_moved WHERE singleton=1",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert!(!generation.is_empty() && !generation.contains(':'));
    let mark = format!("moved:{generation}");
    assert_eq!(
        store.mark("account_registry").await.unwrap().as_ref(),
        Some(&mark)
    );
    mark
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_witness_orders_supply_and_return_and_preserves_unknown_agents() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (store, ledger) = start::<Tables>(root).await;
    seed(&store).await.unwrap();
    let before = Tables::read_main(&store).await.unwrap();
    assert_eq!(
        before["provider_account_operations"][0][3],
        r#"{ "registry":{"revision":1,"accounts":[],"defaults":{}}, "account_id":"default", "revocation_completed":true }"#
    );
    assert_eq!(before.len(), 23);
    assert!(Supply::condition(&store).await.is_err());
    move_out::<Tables>(root, &store, &ledger).await;
    let first = registry_mark(&store).await;
    let handle = handle::Handle::acquire(&store).await.unwrap();
    let moved = handle
        .read(async { bail!("unexpected Main read") }, Tables::read)
        .await
        .unwrap();
    assert_eq!(before, moved);
    let condition = Supply::condition(&store).await.unwrap();
    handle
        .write(async { bail!("unexpected Main write") }, move |tx| {
            condition(tx)
        })
        .await
        .unwrap();
    drop(handle);
    store
        .locate_domain::<Supply>(Some(root.join("home")))
        .await
        .unwrap();
    move_out::<Supply>(root, &store, &ledger).await;
    assert!(store.return_domain::<Tables>(&ledger).await.is_err());
    // Even a restored Main missing the Supply mark cannot bypass the ledger.
    let mark = store.mark("supply").await.unwrap().unwrap();
    store.set_mark("supply", None).await.unwrap();
    assert!(store.return_domain::<Tables>(&ledger).await.is_err());
    store.set_mark("supply", Some(&mark)).await.unwrap();
    store.return_domain::<Supply>(&ledger).await.unwrap();
    store.return_domain::<Tables>(&ledger).await.unwrap();
    assert!(Supply::condition(&store).await.is_err());
    assert_eq!(before, Tables::read_main(&store).await.unwrap());
    assert!(store.mark("account_registry").await.unwrap().is_none());
    move_out::<Tables>(root, &store, &ledger).await;
    let second = registry_mark(&store).await;
    assert_ne!(first, second);
    store
        .set_mark("account_registry", Some(&first))
        .await
        .unwrap();
    let floor = root.join("floor");
    let stale = store
        .move_domain::<Supply>(
            &root.join("home"),
            &ledger,
            &floor,
            &[ledger_format::SUPPLY_PORTOLAN],
        )
        .await;
    assert!(format!("{:#}", stale.unwrap_err()).contains("another move"));
    assert_eq!(
        store.place_of::<Supply>().await,
        crate::store::DomainPlace::Main
    );
    store
        .set_mark("account_registry", Some(&second))
        .await
        .unwrap();
    move_out::<Supply>(root, &store, &ledger).await;
    store.return_domain::<Supply>(&ledger).await.unwrap();
    store.return_domain::<Tables>(&ledger).await.unwrap();
    assert_eq!(before, Tables::read_main(&store).await.unwrap());
}

#[tokio::test]
async fn registry_private_copy_forgets_session_details_only_in_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _ledger) = start::<Tables>(dir.path()).await;
    seed(&store).await.unwrap();
    let rows = Tables::read_main(&store).await.unwrap();
    let copy = Tables::copy(&rows).unwrap();
    let path = copies::write_copy(
        dir.path(),
        Tables::NAME,
        json!({"at_ms":1,"main":copy,"home":copy}),
    )
    .unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let (files, error) = copies::end_copies(dir.path(), i64::MAX - 1).unwrap();
    assert!(error.is_none());
    assert_eq!(files.len(), 1);
    // Purge drops whole copy rows naming the session, including an operation
    // whose plan names it. This fixture names it only in the agent stop.
    // The authoritative journal keeps both rows.
    copies::forget_in_copy(&path, &["session-test".to_owned()].into()).unwrap();
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(!saved.contains("session-test"));
    assert!(saved.contains("revocation_completed"));
    assert!(!saved.contains("omitted"));
    assert!(
        rows["provider_account_agent_stops"][0][4]
            .as_str()
            .unwrap()
            .contains("session-test")
    );
    assert_eq!(Tables::read_main(&store).await.unwrap(), rows);
}

#[test]
fn registry_preserves_denials_and_refuses_divergent_operations() {
    let snapshot = |revision, enabled, revoking| {
        let value = json!({"revision":revision,"accounts":[{"id":"a","enabled":enabled,"revoking":revoking,"unknown":1}]});
        let mut rows: Rows = TABLES.iter().map(|t| (t.name.into(), Vec::new())).collect();
        rows.insert(
            "provider_account_registries".into(),
            vec![vec![
                json!("owner"),
                json!(revision),
                json!(value.to_string()),
            ]],
        );
        rows
    };
    let mut old = snapshot(1, false, true);
    let mut new = snapshot(2, true, false);
    for (one, two) in [(&old, &new), (&new, &old)] {
        let joined = Tables::join(one.clone(), Some(two), &()).unwrap();
        assert_eq!(
            Tables::join(joined.clone(), Some(two), &()).unwrap(),
            joined
        );
        let row = &joined["provider_account_registries"][0];
        let v: Value = serde_json::from_str(row[2].as_str().unwrap()).unwrap();
        assert_eq!(
            v["accounts"][0],
            json!({"id":"a","enabled":false,"revoking":true,"unknown":1})
        );
        assert!(
            !Tables::loses(&joined, &[one, two])
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    let tied = Tables::join(old.clone(), Some(&snapshot(1, true, false)), &()).unwrap();
    assert_eq!(tied["provider_account_registries"][0][1], 2);
    for (side, result) in [(&mut old, "first"), (&mut new, "second")] {
        side.insert(
            "provider_account_operations".into(),
            vec![vec![
                json!("owner"),
                json!("operation"),
                json!("hash"),
                json!(result),
            ]],
        );
    }
    assert!(Tables::join(old, Some(&new), &()).is_err());
}

fn related_rows(side: &str, revision: i64) -> Rows {
    let mut rows: Rows = TABLES.iter().map(|t| (t.name.into(), Vec::new())).collect();
    let member = format!("account:{side}");
    let account = json!({"id":"shared","enabled":revision==2,"revoking":revision==1});
    let mut accounts = vec![account];
    if revision == 2 {
        accounts.push(json!({"id":"added","enabled":true}));
    }
    let registry = json!({"revision":revision,"accounts":accounts});
    // On the other side the entitlement has the same key but a different
    // parent. The placement and share revisions point in opposite directions.
    for (name, row) in [
        (
            "provider_account_registries",
            json!(["o", revision, registry.to_string()]),
        ),
        (
            "account_metadata",
            json!([
                "o",
                "shared",
                "v",
                "subscription",
                "schema",
                "portable",
                "ready",
                1,
                side,
                null,
                null
            ]),
        ),
        (
            "identities",
            json!(["o", side, "v", null, side, "shared", 1]),
        ),
        (
            "entitlements",
            json!(["o", "ent", side, "v", "subscription", "shared", revision]),
        ),
        ("provider_accounts", json!(["o", "shared", "ent"])),
        (
            "browser_placements",
            json!(["o", "key", "machine", side, 3 - revision, 1]),
        ),
        (
            "provider_browser_shares",
            json!(["o", "share", "key", side, 1, revision, null, null]),
        ),
        (
            "provider_browser_share_members",
            json!(["o", member, "share", "family"]),
        ),
        (
            "provider_browser_share_bindings",
            json!(["o", "share", "family", member]),
        ),
    ] {
        rows.get_mut(name)
            .unwrap()
            .push(row.as_array().unwrap().clone());
    }
    if revision == 2 {
        let metadata = rows.get_mut("account_metadata").unwrap();
        let mut added = metadata[0].clone();
        added[1] = json!("added");
        metadata.insert(0, added);
    }
    rows
}

#[tokio::test]
async fn registry_join_keeps_related_rows_and_denials_for_either_choice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _ledger) = start::<Tables>(dir.path()).await;
    let db = store.sqlite();
    let main = related_rows("main", 1);
    let home = related_rows("home", 2);
    for (selected, other) in [(&main, &home), (&home, &main)] {
        let joined = Tables::join(selected.clone(), Some(other), &())?;
        for name in identity::GROUP {
            assert_eq!(joined[name], home[name], "{name}");
        }
        for name in browser::GROUP {
            assert_eq!(joined[name], home[name], "{name}");
        }
        let raw = joined["provider_account_registries"][0][2]
            .as_str()
            .unwrap();
        let registry: Value = serde_json::from_str(raw)?;
        assert_eq!(registry["accounts"][0]["revoking"], true);
        assert_eq!(registry["accounts"][0]["enabled"], false);
        assert_eq!(registry["accounts"][1]["enabled"], false);
        assert_eq!(Tables::join(joined.clone(), Some(other), &())?, joined);
        let mut tx = db.pool.begin().await?;
        transfer::replace(&mut tx, &joined).await?;
        tx.commit().await?;
        assert_eq!(Tables::read_main(&store).await?, joined);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn registry_browser_and_identity_share_one_transaction() -> Result<()> {
    use browser::Operations as Browser;
    use identity::Operations as Identity;
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = handle::Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            let owner = "fake-owner";
            <Tables as Browser>::open_registry(tx, owner)?;
            let (revision, text) = <Tables as Identity>::registry(tx, owner)?.unwrap();
            assert_eq!(revision, 0);
            assert_eq!(
                serde_json::from_str::<super::super::Registry>(&text)?,
                super::super::Registry::default()
            );
            let raw = r#"{ "revision":1, "accounts":[], "defaults":{}, "future":true }"#;
            <Tables as Browser>::save_registry(tx, owner, revision, raw)?;
            <Tables as Browser>::open_registry(tx, owner)?;
            assert_eq!(
                <Tables as Identity>::registry(tx, owner)?,
                Some((1, raw.into()))
            );
            let slot = "browser-retire:fake:machine";
            <Tables as Browser>::insert(tx, owner, slot, "claim", "pending")?;
            <Tables as Browser>::replace(tx, owner, slot, "pending", "confirmed")?;
            assert_eq!(
                <Tables as Browser>::operation(tx, owner, slot)?,
                Some(("claim".into(), "confirmed".into()))
            );
            <Tables as Browser>::confirm_retirement(tx, owner, slot, "claim")?;
            assert!(<Tables as Browser>::operation(tx, owner, slot)?.is_none());
            Ok(())
        })
        .await
}

// Marking the first portable sign-in changes no owner-visible field and
// saves at the same revision. The owner's other rows still follow the choice.
#[test]
fn registry_portable_mark_is_sticky_at_the_same_revision() -> Result<()> {
    let key = "provider_account_registries";
    let mut main = related_rows("main", 2);
    let mut home = related_rows("home", 2);
    let mut registry = super::super::Registry::default();
    for label in ["first", "second"] {
        registry
            .apply(&super::super::Change::Create {
                provider_id: "codex".into(),
                label: label.into(),
            })
            .unwrap();
    }
    assert_eq!(registry.revision, 2);
    main.get_mut(key).unwrap()[0][2] = serde_json::to_string(&registry)?.into();
    registry.accounts[0].portable_credentials = true;
    let marked = serde_json::to_string_pretty(&registry)?;
    home.get_mut(key).unwrap()[0][2] = marked.clone().into();
    for (selected, other) in [(&main, &home), (&home, &main)] {
        let joined = Tables::join(selected.clone(), Some(other), &())?;
        assert_eq!(joined[key][0][1], 2);
        assert_eq!(joined[key][0][2], marked);
        for name in identity::GROUP.into_iter().chain(browser::GROUP) {
            assert_eq!(joined[name], selected[name], "{name}");
        }
        assert_eq!(Tables::join(joined.clone(), Some(other), &())?, joined);
    }
    registry.accounts[0].portable_credentials = false;
    registry.accounts[1].portable_credentials = true;
    main.get_mut(key).unwrap()[0][2] = serde_json::to_string(&registry)?.into();
    let combined = Tables::join(main.clone(), Some(&home), &())?;
    let both: super::super::Registry = serde_json::from_str(combined[key][0][2].as_str().unwrap())?;
    assert!(both.accounts.iter().all(|a| a.portable_credentials));
    // Rename in the Home snapshot, keeping its first mark opposite Main's second.
    let mut renamed: super::super::Registry = serde_json::from_str(&marked)?;
    renamed.accounts[0].label = "different".into();
    home.get_mut(key).unwrap()[0][2] = serde_json::to_string(&renamed)?.into();
    for (selected, other, label) in [(&main, &home, "first"), (&home, &main, "different")] {
        let joined = Tables::join(selected.clone(), Some(other), &())?;
        let value: super::super::Registry =
            serde_json::from_str(joined[key][0][2].as_str().unwrap())?;
        assert_eq!(value.revision, 3);
        assert_eq!(value.accounts[0].label, label);
        assert!(value.accounts.iter().all(|a| a.portable_credentials));
    }
    Ok(())
}

fn check_copy(selected: &Rows, other: &Rows, table: &str) -> Result<()> {
    let joined = Tables::join(selected.clone(), Some(other), &())?;
    let lost = Tables::loses(&joined, &[selected, other]);
    let dir = tempfile::tempdir()?;
    let path = copies::write_copy(
        dir.path(),
        Tables::NAME,
        json!({
            "at_ms":1,"main":Tables::copy(selected)?,"home":Tables::copy(other)?
        }),
    )?;
    assert_eq!(
        std::fs::metadata(&path)?.permissions().mode() & 0o777,
        0o600
    );
    let saved: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(saved["main"], json!(selected));
    assert_eq!(saved["home"], json!(other));
    assert_eq!(joined[table], selected[table]);
    assert!(
        lost.as_array()
            .unwrap()
            .contains(&json!({"side":1,"table":table,"row":0}))
    );
    Ok(())
}

#[test]
fn registry_displaced_groups_are_named_and_retained_privately() -> Result<()> {
    let selected = related_rows("selected", 2);
    let other = related_rows("other", 2);
    check_copy(&selected, &other, "identities")?;
    check_copy(&selected, &other, "provider_browser_share_members")
}

#[test]
fn registry_unchosen_owner_is_named_and_retained_privately() -> Result<()> {
    let empty: Rows = TABLES.iter().map(|t| (t.name.into(), Vec::new())).collect();
    let mut present = related_rows("other", 2);
    let row = &mut present.get_mut("provider_account_registries").unwrap()[0];
    let mut doc: Value = serde_json::from_str(row[2].as_str().unwrap())?;
    for account in doc["accounts"].as_array_mut().unwrap() {
        account["provider_id"] = "test".into();
    }
    row[2] = doc.to_string().into();
    let joined = Tables::join(empty.clone(), Some(&present), &())?;
    let lost = Tables::loses(&joined, &[&empty, &present]);
    let dir = tempfile::tempdir()?;
    let path = copies::write_copy(
        dir.path(),
        Tables::NAME,
        json!({"at_ms":1,"main":Tables::copy(&empty)?,"home":Tables::copy(&present)?}),
    )?;
    assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
    let saved: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert!(saved["main"] == json!(empty) && saved["home"] == json!(present));
    assert!(
        lost.as_array()
            .unwrap()
            .contains(&json!({"side":1,"table":"provider_account_registries","row":0}))
    );
    assert!(
        lost.as_array()
            .unwrap()
            .iter()
            .any(|v| v["owner"] == "o" && v["reason"].is_string())
    );
    for name in ["account_metadata", "provider_browser_shares"] {
        assert_eq!(joined[name], present[name]);
    }
    let closed: Value = serde_json::from_str(
        joined["provider_account_registries"][0][2]
            .as_str()
            .unwrap(),
    )?;
    assert!(
        closed["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["enabled"] == false)
    );
    Ok(())
}
