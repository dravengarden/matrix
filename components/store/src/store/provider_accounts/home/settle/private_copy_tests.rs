use super::*;
use crate::store::{
    ledger_place::choice_tests::{move_out, start},
    supply::dispatch::Holds,
};
use std::{fs, os::unix::fs::PermissionsExt as _};

fn sample(value: &str) -> Rows {
    let mut rows: Rows = TABLES.iter().map(|t| (t.name.into(), vec![])).collect();
    let receipt = json!({"request_id":"test","provider_id":"test","dispatch_recipient_fingerprint":value,
        "input":{"account_id":"default","machine_id":"machine","provider_version":"1","generation_digest":"generation","method":"test"}});
    rows.insert(
        "provider_login_operations".into(),
        vec![vec![
            "owner".into(),
            "op".into(),
            "sensitive-request".into(),
            "test".into(),
            receipt.to_string().into(),
        ]],
    );
    rows
}

#[test]
fn registry_private_projection_omits_sensitive_data() -> Result<()> {
    let mut rows = sample("sensitive-value");
    let receipt = json!({"registry":{"revision":1,"accounts":[],"defaults":{}},"account_id":"default",
        "remote_wipes":{"m":{"grant_operation":"test","machine_id":"m","recipient_fingerprint":"sensitive-nested","generation":1}}});
    rows.insert(
        "provider_account_operations".into(),
        vec![vec![
            "owner".into(),
            "other".into(),
            "sensitive-request".into(),
            receipt.to_string().into(),
        ]],
    );
    let copy = Tables::copy(&rows)?;
    assert!(!copy.to_string().contains("sensitive"));
    let dir = tempfile::tempdir()?;
    let path = Tables::save_copy(
        dir.path(),
        json!({"domain":Tables::NAME,"at_ms":1,"accept":"sensitive-choice","main":copy,"home":copy}),
        &rows,
        &rows,
    )?;
    assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
    let saved = fs::read_to_string(path)?;
    assert!(!saved.contains("sensitive"));
    assert!(
        saved.contains("agree") && saved.contains("present") && saved.contains("grant_operation")
    );
    Ok(())
}

#[test]
fn registry_private_projection_refuses_unclassified_history() {
    let mut rows = sample("sensitive-value");
    rows.insert("provider_account_operations".into(),vec![vec!["owner".into(),"other".into(),"sensitive-request".into(),
        r#"{"registry":{"revision":1,"accounts":[],"defaults":{}},"account_id":"default","future":"sensitive-old"}"#.into()]]);
    let Err(error) = Tables::copy(&rows) else {
        panic!("unclassified history was copied")
    };
    let reason = format!("{error:#}");
    assert!(reason.contains("unclassified") && !reason.contains("sensitive"));
}

#[test]
fn registry_private_projection_refuses_divergent_evidence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let a = sample("sensitive-first");
    let b = sample("sensitive-second");
    let result = Tables::save_copy(
        dir.path(),
        json!({"at_ms":1,"main":Tables::copy(&a)?,"home":Tables::copy(&b)?}),
        &a,
        &b,
    );
    assert!(result.is_err());
    assert_eq!(dir.path().read_dir()?.count(), 0);
    Ok(())
}

#[tokio::test]
async fn registry_return_refuses_dispatch_in_main_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let before = store.mark("account_registry").await?;
    store.set_mark("dispatch", Some("moved:other")).await?;
    assert!(store.return_domain::<Tables>(&ledger).await.is_err());
    assert_eq!(store.mark("account_registry").await?, before);
    Ok(())
}

#[tokio::test]
async fn registry_return_refuses_dispatch_in_home_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    store
        .locate_domain::<Holds>(Some(dir.path().join("home")))
        .await?;
    move_out::<Holds>(dir.path(), &store, &ledger).await;
    let before = store.mark("account_registry").await?;
    let dispatch = store.mark("dispatch").await?;
    assert!(store.return_domain::<Tables>(&ledger).await.is_err());
    store.set_mark("dispatch", None).await?;
    assert!(store.return_domain::<Tables>(&ledger).await.is_err());
    assert_eq!(store.mark("account_registry").await?, before);
    store.set_mark("dispatch", dispatch.as_deref()).await?;
    store.return_domain::<Holds>(&ledger).await?;
    store.return_domain::<Tables>(&ledger).await?;
    Ok(())
}

#[tokio::test]
async fn registry_differing_return_preserves_authority_and_only_copies_safe_fields() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    let before = sample("sensitive-value");
    let mut tx = store.sqlite().pool.begin().await?;
    transfer::replace(&mut tx, &before).await?;
    tx.commit().await?;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let mark = store.mark("account_registry").await?;
    let folder = dir.path().join("home/before-choices");
    for variant in ["unknown", "different", "valid"] {
        let mut after = sample(if variant == "different" {
            "sensitive-change"
        } else {
            "sensitive-value"
        });
        let cell = &mut after.get_mut("provider_login_operations").unwrap()[0][4];
        let mut doc: Value = serde_json::from_str(cell.as_str().unwrap())?;
        doc["cancel_requested"] = true.into();
        if variant == "unknown" {
            doc["input"]["future"] = "sensitive-old".into();
        }
        let value = doc.to_string();
        *cell = value.clone().into();
        handle::Handle::acquire(&store)
            .await?
            .write(async { bail!("expected Home") }, move |tx| {
                tx.execute(
                    "UPDATE core_account_registry_provider_login_operations SET value=?",
                    [value],
                )?;
                Ok(())
            })
            .await?;
        let result = store.return_domain::<Tables>(&ledger).await;
        if variant != "valid" {
            let Err(error) = result else {
                panic!("unsafe return succeeded")
            };
            assert!(!format!("{error:#}").contains("sensitive"));
            ensure!(
                Tables::read_main(&store).await? == before,
                "refused return changed Main"
            );
            ensure!(
                store.mark("account_registry").await? == mark,
                "refused return changed placement"
            );
            assert!(!folder.exists() || folder.read_dir()?.count() == 0);
            continue;
        }
        result?;
        ensure!(
            Tables::read_main(&store).await? == after,
            "accepted return changed evidence"
        );
        let files = folder.read_dir()?.collect::<std::io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 1);
        let saved = fs::read_to_string(files[0].path())?;
        assert!(!saved.contains("sensitive"));
        let copy: Value = serde_json::from_str(&saved)?;
        assert!(copy["main"] == Tables::copy(&before)? && copy["home"] == Tables::copy(&after)?);
        assert_eq!(copy["until_ms"], i64::MAX);
    }
    Ok(())
}

#[test]
fn registry_copy_classifies_grants_and_routes() -> Result<()> {
    let mut rows = sample("sensitive-value");
    let grant = json!({"operation_id":"g","account_id":"default","machine_id":"m","provider_id":"test",
        "candidate_fingerprint":"sensitive-candidate","recipient_fingerprint":"sensitive-recipient",
        "identity_fingerprint":"sensitive-identity","expected_generation":1,"registry_revision":2,
        "phase":{"state":"prepared"}});
    rows.insert(
        "provider_account_grants".into(),
        vec![vec![
            "owner".into(),
            "g".into(),
            "sensitive-request".into(),
            grant.to_string().into(),
        ]],
    );
    rows.insert(
        "provider_grant_routes".into(),
        vec![vec!["sensitive-route".into(), "owner".into(), "g".into()]],
    );
    let saved = Tables::copy(&rows)?.to_string();
    assert!(!saved.contains("sensitive") && saved.contains("prepared"));
    Ok(())
}

#[test]
fn registry_projection_rejects_shadowed_fields_and_lost_evidence() -> Result<()> {
    let mut rows = sample("sensitive-value");
    let mut old = rows.clone();
    old.get_mut("provider_login_operations").unwrap().clear();
    let dir = tempfile::tempdir()?;
    assert!(Tables::save_copy(dir.path(), json!({"at_ms":1}), &rows, &old).is_err());
    assert_eq!(dir.path().read_dir()?.count(), 0);
    rows.insert(
        REGISTRIES.into(),
        vec![vec![
            "o".into(),
            1.into(),
            r#"{"revision":1,"accounts":[{"unclassified":"sensitive-value"}],"accounts":[]}"#
                .into(),
        ]],
    );
    assert!(Tables::copy(&rows).is_err());
    Ok(())
}

#[test]
fn registry_projection_keeps_safe_bytes_and_compares_both_sides() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rows = sample("sensitive-value");
    let raw =
        r#"{ "registry":{"revision":1,"accounts":[],"defaults":{}}, "account_id":"default" }"#;
    rows.insert(
        "provider_account_operations".into(),
        vec![vec![
            "o".into(),
            "id".into(),
            "sensitive-operation".into(),
            raw.into(),
        ]],
    );
    let mut old = rows.clone();
    let cell = &mut old.get_mut("provider_login_operations").unwrap()[0][4];
    let mut doc: Value = serde_json::from_str(cell.as_str().unwrap())?;
    doc.as_object_mut()
        .unwrap()
        .remove("dispatch_recipient_fingerprint");
    *cell = doc.to_string().into();
    let path = Tables::save_copy(dir.path(), json!({"at_ms":1,"keep":"main"}), &old, &rows)?;
    let saved = fs::read_to_string(path)?;
    assert!(!saved.contains("sensitive"));
    let copy: Value = serde_json::from_str(&saved)?;
    ensure!(
        copy["home"]["provider_account_operations"][0][3] == raw,
        "approved evidence was rewritten"
    );
    assert!(
        copy["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["main_present"] == false
                && v["home_present"] == true
                && v["agree"] == false)
    );
    Ok(())
}
