use super::super::{Domain, Settle, handle::Handle};
use super::*;
use crate::store::{
    ledger_place::choice_tests::{move_out, start},
    provider_accounts::Change,
};
use anyhow::bail;
use serde_json::json;

const OWNER: &str = "test-owner";
const ID: &str = "00000000-0000-4000-8000-000000000001";
const SECOND: &str = "00000000-0000-4000-8000-000000000002";
const MACHINE: &str = "test-machine";
const INSTANCE: &str = "test-instance";

// Fake the sibling's operation interface using the same transaction, so
// rollback checks cover both the browser row and its receipt.
struct Fake;
impl Operations for Fake {
    fn registry(tx: &Tx<'_>, owner: &str) -> Result<Option<(i64, String)>> {
        Ok(tx
            .query_row(
                "SELECT revision,value FROM core_account_registry_rows WHERE owner_user_id=?",
                [owner],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    fn save_registry(tx: &Tx<'_>, owner: &str, expected: i64, value: &str) -> Result<()> {
        ensure!(tx.execute("UPDATE core_account_registry_rows SET revision=revision+1,value=? WHERE owner_user_id=? AND revision=?",
            params![value,owner,expected])?==1,"registry changed");
        Ok(())
    }
    fn operation(tx: &Tx<'_>, owner: &str, id: &str) -> Result<Option<(String, String)>> {
        Ok(tx.query_row("SELECT request_hash,result FROM core_account_registry_provider_account_operations WHERE owner_user_id=? AND operation_id=?",
            [owner,id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }
    fn insert(tx: &Tx<'_>, owner: &str, id: &str, hash: &str, result: &str) -> Result<()> {
        tx.execute(
            "INSERT INTO core_account_registry_provider_account_operations VALUES(?,?,?,?)",
            [owner, id, hash, result],
        )?;
        Ok(())
    }
    fn replace(tx: &Tx<'_>, owner: &str, id: &str, before: &str, result: &str) -> Result<()> {
        ensure!(
            tx.execute(
                "UPDATE core_account_registry_provider_account_operations SET result=?
            WHERE owner_user_id=? AND operation_id=? AND result=?",
                [result, owner, id, before]
            )? == 1,
            "changed receipt"
        );
        Ok(())
    }
    fn confirm_retirement(tx: &Tx<'_>, owner: &str, slot: &str, hash: &str) -> Result<()> {
        ensure!(tx.execute("DELETE FROM core_account_registry_provider_account_operations WHERE owner_user_id=? AND operation_id=? AND request_hash=?",
            [owner,slot,hash])?==1,"changed retirement");
        Ok(())
    }
}

fn account() -> ProviderAccountId {
    ID.to_owned().try_into().unwrap()
}
fn accounts(revision: i64, enabled: bool, revoking: bool) -> String {
    let entry = |id: &str| {
        json!({"id":id,"provider_id":"codex","label":"test","enabled":enabled,
        "revoking":revoking,"browser_enabled":true})
    };
    json!({"revision":revision,"accounts":[entry(ID),entry(SECOND)],"defaults":{}}).to_string()
}

fn seed(tx: &Tx<'_>) -> Result<()> {
    tx.execute(
        "INSERT INTO core_account_registry_rows VALUES(?,1,?)",
        params![OWNER, accounts(1, true, false)],
    )?;
    Ok(())
}

fn admission<'a>(
    account: &'a ProviderAccountId,
    key: &'a ProviderAccountId,
    revision: i64,
) -> Admission<'a> {
    Admission {
        owner: OWNER,
        account,
        revision,
        key,
        machine: MACHINE,
        instance: INSTANCE,
        incarnation: 7,
        held: Some(false),
        current: &|_| true,
    }
}

fn request(key: &ProviderAccountId) -> PendingNavigationRecord {
    PendingNavigationRecord {
        request_id: "nav".into(),
        owner_user_id: OWNER.into(),
        browser_key: key.clone(),
        machine_id: MACHINE.into(),
        instance_id: INSTANCE.into(),
        incarnation: 7,
        observed_at_ms: 21,
        started_at_ms: 22,
    }
}

fn change(tx: &Tx<'_>, op: &str, revision: i64, change: Change) -> Result<String> {
    mutate::<Fake>(
        tx,
        OWNER,
        op,
        &Mutation {
            expected_revision: revision,
            change,
        },
        20,
    )
}
fn create(tx: &Tx<'_>) -> Result<String> {
    let new = || Change::CreateBrowserShare {
        label: "test".into(),
    };
    let result = change(tx, "create", 1, new())?;
    assert_eq!(change(tx, "create", 1, new())?, result);
    assert!(change(tx, "create", 2, new()).is_err());
    let receipt: Value = serde_json::from_str(&result)?;
    let id = receipt["browser_share_id"].as_str().unwrap();
    change(
        tx,
        "join",
        2,
        Change::SetBrowserShare {
            member: Member::account(account()),
            share_id: Some(id.into()),
        },
    )?;
    Ok(id.into())
}

#[tokio::test]
async fn shared_profile_reset_keeps_the_fence_until_confirmation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            seed(tx)?;
            let id = create(tx)?;
            let key = share_key(OWNER, &id);
            let account = account();
            assert!(shares(tx, "other")?.shares.is_empty());
            let other = || Change::SetBrowserShare {
                member: Member::account(SECOND.to_owned().try_into().unwrap()),
                share_id: Some(id.clone()),
            };
            assert!(change(tx, "conflict", 3, other()).is_err());
            let admitted = admission(&account, &key, 3);
            admitted.admit::<Fake>(tx, 20)?;
            assert!(
                admission(&account, &account, 3)
                    .admit::<Fake>(tx, 20)
                    .is_err()
            );
            assert!(admitted.record_navigation::<Fake>(tx, &request(&key))?);
            let reset = |revision| {
                begin_profile_reset(
                    tx,
                    OWNER,
                    (&id, revision),
                    (MACHINE, 0),
                    "reset",
                    30,
                    |_| false,
                )
            };
            assert!(reset(2).is_err());
            assert!(finish_navigation(tx, &request(&key))?);
            change(
                tx,
                "leave",
                3,
                Change::SetBrowserShare {
                    member: Member::account(account),
                    share_id: None,
                },
            )?;
            assert!(change(tx, "bound", 4, other()).is_err());
            assert!(reset(2).is_err());
            reset(3)?;
            assert!(reset(3).is_err());
            assert!(change(tx, "pending", 4, other()).is_err());
            assert_eq!(finish_reset::<Fake>(tx, OWNER, &id, "stale", true)?, None);
            assert!(
                shares(tx, OWNER)?
                    .share(&id)
                    .unwrap()
                    .pending_reset
                    .is_some()
            );
            assert_eq!(
                finish_reset::<Fake>(tx, OWNER, &id, "reset", true)?,
                Some(5)
            );
            change(tx, "rejoin", 5, other())?;
            change(
                tx,
                "delete",
                6,
                Change::DeleteBrowserShare {
                    share_id: id.clone(),
                },
            )?;
            assert!(share_revoked::<Fake>(tx, OWNER, &id, MACHINE, INSTANCE, || false).is_err());
            assert!(share_revoked::<Fake>(
                tx,
                OWNER,
                &id,
                MACHINE,
                INSTANCE,
                || true
            )?);
            assert!(shares(tx, OWNER)?.shares.is_empty());
            Ok(())
        })
        .await
}

#[tokio::test]
async fn navigation_retry_and_stale_incarnation_cannot_change_the_fence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            seed(tx)?;
            let key = account();
            let admit = admission(&key, &key, 1);
            admit.admit::<Fake>(tx, 20)?;
            let mut profile = placement(tx, OWNER, &key, MACHINE)?.unwrap();
            profile.profile_revision = 9;
            assert!(observe_profile(tx, OWNER, &profile)?);
            admit.admit::<Fake>(tx, 21)?;
            assert_eq!(
                placement(tx, OWNER, &key, MACHINE)?
                    .unwrap()
                    .profile_revision,
                9
            );
            let record = request(&key);
            let mut stale = record.clone();
            stale.incarnation -= 1;
            assert!(admit.record_navigation::<Fake>(tx, &stale).is_err());
            assert!(admit.record_navigation::<Fake>(tx, &record)?);
            assert!(!admit.record_navigation::<Fake>(tx, &record)?);
            assert!(!finish_navigation(tx, &stale)?);
            let mut conflict = record.clone();
            conflict.started_at_ms += 1;
            assert!(admit.record_navigation::<Fake>(tx, &conflict).is_err());
            assert!(pending(tx, OWNER, &key, 23, |_| false)?);
            assert!(!pending(tx, OWNER, &key, 23, |_| true)?);
            assert!(!pending(
                tx,
                OWNER,
                &key,
                22 + PENDING_NAVIGATION_TTL_MS,
                |_| false
            )?);
            Ok(())
        })
        .await?;
    drop(handle);
    store.return_domain::<Tables>(&ledger).await?;
    let rows = Tables::read_main(&store).await?;
    assert_eq!(rows["browser_pending_navigations"].len(), 1);
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    Handle::acquire(&store)
        .await?
        .write(async { bail!("unexpected Main") }, |tx| {
            let key = account();
            let record = request(&key);
            assert!(!admission(&key, &key, 1).record_navigation::<Fake>(tx, &record)?);
            assert!(finish_navigation(tx, &record)?);
            Ok(())
        })
        .await
}

fn report() -> Evidence {
    Evidence {
        machine_id: MACHINE.into(),
        instance_id: INSTANCE.into(),
        operation_id: "wipe".into(),
        profile_revision: 9,
        observed_at_ms: 30,
    }
}

#[tokio::test]
async fn refusal_and_revocation_evidence_survive_rollback_and_retry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            seed(tx)?;
            let key = account();
            let mut admit = admission(&key, &key, 1);
            for hold in [None, Some(true)] {
                admit.held = hold;
                assert!(admit.admit::<Fake>(tx, 18).is_err());
            }
            admit.held = Some(false);
            admit.current = &|_| false;
            assert!(admit.admit::<Fake>(tx, 18).is_err());
            assert!(placement(tx, OWNER, &key, MACHINE)?.is_none());
            let admit = admission(&key, &key, 1);
            admit.admit::<Fake>(tx, 20)?;
            admit.record_navigation::<Fake>(tx, &request(&key))?;
            Fake::save_registry(tx, OWNER, 1, &accounts(2, false, false))?;
            assert!(admission(&key, &key, 2).admit::<Fake>(tx, 31).is_err());
            Fake::save_registry(tx, OWNER, 2, &accounts(3, true, true))?;
            assert!(admission(&key, &key, 3).admit::<Fake>(tx, 31).is_err());
            Fake::save_registry(tx, OWNER, 3, &accounts(4, true, false))?;
            let target = placement(tx, OWNER, &key, MACHINE)?.unwrap();
            assert!(claim_retirement::<Fake>(tx, OWNER, &target, "wipe")?);
            assert!(!claim_retirement::<Fake>(tx, OWNER, &target, "retry")?);
            assert!(admission(&key, &key, 4).admit::<Fake>(tx, 31).is_err());
            Fake::save_registry(tx, OWNER, 4, &accounts(5, false, true))?;
            let plan = json!({"account_id":ID,"future":42,"revocation":{
            "sessions":[{"agent_no":i32::MAX}],
            "browsers":[{"machine_id":MACHINE,"instance_id":INSTANCE}]}});
            Fake::insert(tx, OWNER, "disable", "request", &plan.to_string())
        })
        .await?;
    // The external observation changes after the receipt and deletions.
    // An error must roll all of them back.
    let failed = handle
        .write(async { bail!("unexpected Main") }, |tx| {
            let first = std::cell::Cell::new(true);
            revoked::<Fake>(tx, OWNER, "disable", &report(), || first.replace(false))
        })
        .await;
    assert!(failed.is_err());
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            let key = account();
            assert!(placement(tx, OWNER, &key, MACHINE)?.is_some());
            assert!(navigation(tx, "nav")?.is_some());
            let receipt = || -> Result<Value> {
                Ok(serde_json::from_str(
                    &Fake::operation(tx, OWNER, "disable")?.unwrap().1,
                )?)
            };
            assert!(receipt()?["browser_revocations"].is_null());
            let mut stale = report();
            stale.instance_id = "stale".into();
            assert!(revoked::<Fake>(tx, OWNER, "disable", &stale, || true).is_err());
            revoked::<Fake>(tx, OWNER, "disable", &report(), || true)?;
            revoked::<Fake>(tx, OWNER, "disable", &report(), || {
                panic!("historical reply")
            })?;
            assert!(revoked::<Fake>(tx, OWNER, "disable", &stale, || true).is_err());
            assert!(placement(tx, OWNER, &key, MACHINE)?.is_none());
            assert!(navigation(tx, "nav")?.is_none());
            assert!(Fake::operation(tx, OWNER, &retirement_slot(&key, MACHINE))?.is_none());
            assert_eq!(
                receipt()?["revocation"]["sessions"][0]["agent_no"],
                i32::MAX
            );
            assert_eq!(receipt()?["future"], 42);
            assert_eq!(
                receipt()?["browser_revocations"][MACHINE],
                serde_json::to_value(report())?
            );
            Ok(())
        })
        .await
}

#[tokio::test]
async fn legacy_bindings_and_unreadable_reset_text_round_trip_verbatim() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    let key = share_key(OWNER, ID);
    let raw = r#"{ "operation_id":"pending", "future": [ 1, 2 ] }"#;
    store.execute_for_test(&format!("INSERT INTO provider_browser_shares VALUES('{OWNER}','{ID}','{}','share',1,1,NULL,'{raw}')",key.as_str())).await?;
    store
        .execute_for_test(&format!(
            "INSERT INTO provider_browser_share_members VALUES('{OWNER}','card:old','{ID}','old')"
        ))
        .await?;
    store
        .execute_for_test(&format!(
            "INSERT INTO provider_browser_share_bindings VALUES('{OWNER}','{ID}','old','card:old')"
        ))
        .await?;
    store
        .execute_for_test(&format!(
            "INSERT INTO provider_legacy_browsers VALUES('{OWNER}','old')"
        ))
        .await?;
    let before = Tables::read_main(&store).await?;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    store.return_domain::<Tables>(&ledger).await?;
    assert_eq!(Tables::read_main(&store).await?, before);
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            seed(tx)?;
            assert!(shares(tx, OWNER).is_err());
            assert_eq!(retire_cards::<Fake>(tx)?, 1);
            assert_eq!(retire_cards::<Fake>(tx)?, 0);
            assert_eq!(registry::<Fake>(tx, OWNER)?.revision, 2);
            Ok(())
        })
        .await?;
    drop(handle);
    store.return_domain::<Tables>(&ledger).await?;
    let after = Tables::read_main(&store).await?;
    assert!(after["provider_browser_share_members"].is_empty());
    assert!(after["provider_legacy_browsers"].is_empty());
    assert_eq!(
        after["provider_browser_share_bindings"],
        before["provider_browser_share_bindings"]
    );
    assert_eq!(after["provider_browser_shares"][0][5], 2);
    assert_eq!(after["provider_browser_shares"][0][7], raw);
    Ok(())
}

#[test]
fn restore_keeps_the_selected_browser_group_and_names_every_displaced_row() -> Result<()> {
    let snapshot = |v: i64| -> Rows {
        let key = share_key(OWNER, ID);
        let member = if v == 1 { ID } else { SECOND };
        let member = format!("account:{member}");
        let instance = format!("instance-{v}");
        let mut rows = Rows::new();
        for (name, row) in [
            (
                "browser_placements",
                json!([OWNER, key, MACHINE, instance, v, 1]),
            ),
            (
                "browser_pending_navigations",
                json!(["nav", OWNER, key, MACHINE, instance, v, 1, 2]),
            ),
            (
                "provider_browser_shares",
                json!([OWNER, ID, key, "private-label", 1, v, null, null]),
            ),
            (
                "provider_browser_share_members",
                json!([OWNER, member, ID, "family"]),
            ),
            (
                "provider_browser_share_bindings",
                json!([OWNER, ID, "family", member]),
            ),
            (
                "provider_legacy_browsers",
                json!([OWNER, format!("old-{v}")]),
            ),
        ] {
            rows.insert(name.into(), vec![row.as_array().unwrap().clone()]);
        }
        rows
    };
    let (main, home) = (snapshot(1), snapshot(2));
    for (selected, other) in [(&main, &home), (&home, &main)] {
        let mut kept = selected.clone();
        reconcile(&mut kept, other)?;
        assert_eq!(&kept, selected);
        let losses = Tables::loses(&kept, &[selected, other]);
        let copy = Tables::copy(other)?;
        for name in GROUP {
            assert_eq!(copy[name], json!(other[name]));
            assert!(
                losses
                    .as_array()
                    .unwrap()
                    .contains(&json!({"side":1,"table":name,"row":0}))
            );
        }
        assert!(!losses.to_string().contains("private-label"));
        kept.remove("provider_browser_share_members");
        assert!(reconcile(&mut kept, other).is_err());
    }
    Ok(())
}
