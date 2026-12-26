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
    fn open_registry(tx: &Tx<'_>, owner: &str) -> Result<()> {
        tx.execute("INSERT INTO core_account_registry_rows VALUES(?,0,?) ON CONFLICT(owner_user_id) DO NOTHING",
            params![owner,serde_json::to_string(&Registry::default())?])?;
        Ok(())
    }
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
            assert!(share_revoked::<Fake>(tx, OWNER, &id, MACHINE, || false).is_err());
            assert!(share_revoked::<Fake>(tx, OWNER, &id, MACHINE, || true)?);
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
            profile.profile_revision = 2;
            profile.instance_id = "restarted".into();
            assert!(observe_profile(tx, OWNER, &profile)?);
            assert_eq!(
                placement(tx, OWNER, &key, MACHINE)?
                    .unwrap()
                    .profile_revision,
                2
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
            let claim = claim_retirement::<Fake>(tx, OWNER, &target, "wipe")?.unwrap();
            let mut newer = target.clone();
            newer.profile_revision += 1;
            observe_profile(tx,OWNER,&newer)?;
            let pending = claim_retirement::<Fake>(tx, OWNER, &target, "retry")?.unwrap();
            assert_eq!(pending.operation_id, "wipe");
            assert_eq!(pending.before_revision, claim.before_revision);
            tx.execute("UPDATE core_account_registry_browser_placements SET instance_id='older' WHERE owner_user_id=?", [OWNER])?;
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
    assert!(Tables::copy(&before).is_err());
    // The second return changes rows and therefore needs a classified copy.
    let raw = r#"{ "operation_id":"pending", "machine_id":"test-machine", "expected_profile_revision":0, "started_ms":20, "released":[] }"#;
    store
        .execute_for_test(&format!(
            "UPDATE provider_browser_shares SET pending_reset='{raw}'"
        ))
        .await?;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            seed(tx)?;
            assert!(
                shares(tx, OWNER)?
                    .share(ID)
                    .unwrap()
                    .pending_reset
                    .is_some()
            );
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

fn snapshot(owner: &str, v: i64) -> Rows {
    let key = share_key(owner, ID);
    let member = if v == 1 { ID } else { SECOND };
    let member = format!("account:{member}");
    let instance = format!("instance-{v}");
    let mut rows = empty_rows();
    for (name, row) in [
        (
            "browser_placements",
            json!([owner, key, MACHINE, instance, v, 1]),
        ),
        (
            "browser_pending_navigations",
            json!([
                format!("nav-{owner}"),
                owner,
                key,
                MACHINE,
                INSTANCE,
                1,
                1,
                2
            ]),
        ),
        (
            "provider_browser_shares",
            json!([owner, ID, key, "private-label", 1, v, null, null]),
        ),
        (
            "provider_browser_share_members",
            json!([owner, member, ID, "family"]),
        ),
        (
            "provider_browser_share_bindings",
            json!([owner, ID, "family", member]),
        ),
        (
            "provider_legacy_browsers",
            json!([owner, format!("old-{v}")]),
        ),
    ] {
        rows.insert(name.into(), vec![row.as_array().unwrap().clone()]);
    }
    rows
}

fn check_displaced(main: &Rows, home: &Rows, joined: &Rows) -> Result<()> {
    use super::super::CoreTables as _;
    use crate::store::ledger_place::copies;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir()?;
    let path = copies::write_copy(
        dir.path(),
        Tables::NAME,
        json!({"at_ms":1,"main":Tables::copy(main)?,"home":Tables::copy(home)?}),
    )?;
    assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
    let saved: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    assert_eq!(saved["main"], json!(main));
    assert_eq!(saved["home"], json!(home));
    check_losses(main, home, joined);
    Ok(())
}

fn check_losses(main: &Rows, home: &Rows, joined: &Rows) {
    let losses = Tables::loses(joined, &[main, home]);
    for (side, rows) in [main, home].into_iter().enumerate() {
        for name in GROUP {
            for (row, old) in rows[name].iter().enumerate() {
                assert_eq!(
                    losses
                        .as_array()
                        .unwrap()
                        .contains(&json!({"side":side,"table":name,"row":row})),
                    !joined[name].contains(old)
                );
            }
        }
    }
    assert!(!losses.to_string().contains("private-label"));
}

#[test]
fn restore_keeps_the_selected_browser_group_on_a_tie() -> Result<()> {
    let (main, home) = (snapshot(OWNER, 1), snapshot(OWNER, 2));
    for (selected, other) in [(&main, &home), (&home, &main)] {
        let mut joined = selected.clone();
        reconcile_owners(&mut joined, other, &BTreeSet::new())?;
        assert_eq!(&joined, selected);
        check_displaced(&main, &home, &joined)?;
        joined.remove("provider_browser_share_members");
        assert!(reconcile_owners(&mut joined, other, &BTreeSet::new()).is_err());
    }
    Ok(())
}

#[test]
fn newer_registry_selects_the_entire_browser_group_per_owner_before_fences() -> Result<()> {
    let combine = |mut left: Rows, right: Rows| {
        for name in GROUP {
            left.get_mut(name)
                .unwrap()
                .extend(right[name].iter().cloned());
        }
        left
    };
    let mut main = combine(snapshot("alpha", 1), snapshot("beta", 2));
    let home = combine(snapshot("alpha", 2), snapshot("beta", 1));
    let pending = json!(serde_json::to_string(&PendingReset {
        operation_id: "pending".into(),
        machine_id: MACHINE.into(),
        expected_profile_revision: 0,
        started_ms: 20,
        released: Vec::new(),
    })?);
    main.get_mut("provider_browser_shares").unwrap()[0][7] = pending.clone();
    let mut expected = combine(snapshot("alpha", 2), snapshot("beta", 2));
    expected.get_mut("provider_browser_shares").unwrap()[0][7] = pending;
    for (selected, other, newer) in [(&main, &home, "alpha"), (&home, &main, "beta")] {
        let mut joined = selected.clone();
        reconcile_owners(&mut joined, other, &BTreeSet::from([newer.into()]))?;
        assert_eq!(joined, expected);
        check_displaced(&main, &home, &joined)?;
    }
    Ok(())
}

#[test]
fn other_only_owner_remains_in_choice_and_private_copy_without_restoring_membership() -> Result<()>
{
    let empty = empty_rows();
    let mut other = snapshot(OWNER, 1);
    other.insert(
        "provider_account_registries".into(),
        vec![vec![
            json!(OWNER),
            json!(1),
            json!(accounts(1, true, false)),
        ]],
    );
    let mut joined = empty.clone();
    reconcile_owners(&mut joined, &other, &BTreeSet::new())?;
    for name in GROUP {
        if matches!(name, "browser_placements" | "browser_pending_navigations") {
            assert_eq!(joined[name], other[name]);
        } else {
            assert!(joined[name].is_empty());
        }
    }
    check_displaced(&empty, &other, &joined)?;
    check_displaced(&other, &empty, &joined)
}

#[tokio::test]
async fn moving_a_member_invalidates_resets_of_the_previous_share() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    Handle::acquire(&store)
        .await?
        .write(async { bail!("unexpected Main") }, |tx| {
            seed(tx)?;
            let a = create(tx)?;
            let old = shares(tx, OWNER)?.share(&a).unwrap().revision;
            let result = change(
                tx,
                "second",
                3,
                Change::CreateBrowserShare {
                    label: "second".into(),
                },
            )?;
            let b = serde_json::from_str::<Receipt>(&result)?
                .browser_share_id
                .unwrap();
            change(
                tx,
                "switch",
                4,
                Change::SetBrowserShare {
                    member: Member::account(account()),
                    share_id: Some(b.clone()),
                },
            )?;
            let state = shares(tx, OWNER)?;
            assert_eq!(state.share(&a).unwrap().revision, old + 1);
            assert_eq!(state.share(&b).unwrap().revision, 2);
            let error =
                begin_profile_reset(tx, OWNER, (&a, old), (MACHINE, 0), "reset", 30, |_| false)
                    .unwrap_err();
            assert_eq!(error.to_string(), "browser_identity_changed");
            Ok(())
        })
        .await
}

#[tokio::test]
async fn first_share_opens_an_empty_registry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    Handle::acquire(&store)
        .await?
        .write(async { bail!("unexpected Main") }, |tx| {
            change(
                tx,
                "first",
                0,
                Change::CreateBrowserShare {
                    label: "first".into(),
                },
            )?;
            assert_eq!(registry::<Fake>(tx, OWNER)?.revision, 1);
            assert_eq!(shares(tx, OWNER)?.shares.len(), 1);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn unreadable_reset_only_fences_its_share_and_allows_deletion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    Handle::acquire(&store).await?.write(async { bail!("unexpected Main") }, |tx| {
        seed(tx)?;
        let id = create(tx)?;
        tx.execute("UPDATE core_account_registry_provider_browser_shares SET pending_reset='broken' WHERE share_id=?",[&id])?;
        tx.execute("INSERT INTO core_account_registry_provider_browser_share_bindings VALUES(?,?, 'other','unknown')",[OWNER,&id])?;
        let key = share_key(OWNER,&id);
        admission(&account(),&key,3).admit::<Fake>(tx,20)?;
        assert_eq!(finish_reset::<Fake>(tx,OWNER,&id,"",true)?,None);
        assert!(begin_profile_reset(tx,OWNER,(&id,2),(MACHINE,0),"reset",30, |_|false).is_err());
        change(tx,"second",3,Change::CreateBrowserShare{label:"second".into()})?;
        let raw:String = tx.query_row("SELECT pending_reset FROM core_account_registry_provider_browser_shares WHERE share_id=?",[&id],|r|r.get(0))?;
        assert_eq!(raw,"broken");
        change(tx,"delete",4,Change::DeleteBrowserShare{share_id:id.clone()})?;
        assert!(share_revoked::<Fake>(tx,OWNER,&id,MACHINE,||true)?);
        let after = shares(tx,OWNER)?;
        assert!(after.share(&id).is_none());
        assert_eq!(after.shares.len(),1);
        Ok(())
    }).await
}

fn empty_rows() -> Rows {
    super::super::TABLES
        .iter()
        .map(|table| (table.name.to_string(), Vec::new()))
        .collect()
}

fn both_choices(table: &str, before: Option<Value>, after: Value) -> Result<()> {
    let mut main = empty_rows();
    let mut home = empty_rows();
    if let Some(before) = before {
        main.insert(table.into(), vec![serde_json::from_value(before)?]);
    }
    home.insert(table.into(), vec![serde_json::from_value(after)?]);
    for (selected, other) in [(&main, &home), (&home, &main)] {
        let mut joined = selected.clone();
        if table == "provider_account_operations" {
            joined = Tables::join(joined, Some(other), &())?;
        } else {
            reconcile_owners(&mut joined, other, &BTreeSet::new())?;
        }
        assert_eq!(joined[table], home[table]);
    }
    Ok(())
}

#[test]
fn deletion_survives_either_browser_choice() -> Result<()> {
    let key = share_key(OWNER, ID);
    both_choices(
        "provider_browser_shares",
        Some(json!([OWNER, ID, key, "label", 1, 1, null, null])),
        json!([OWNER, ID, key, "label", 1, 1, 23, null]),
    )
}

#[test]
fn reset_text_survives_either_browser_choice() -> Result<()> {
    let key = share_key(OWNER, ID);
    both_choices(
        "provider_browser_shares",
        Some(json!([OWNER, ID, key, "label", 1, 1, null, null])),
        json!([OWNER, ID, key, "label", 1, 1, null, r#"{ "future": 123 }"#]),
    )
}

#[test]
fn navigation_survives_either_browser_choice() -> Result<()> {
    both_choices(
        "browser_pending_navigations",
        None,
        json!(["nav", OWNER, ID, MACHINE, INSTANCE, 7, 21, 22]),
    )
}

#[test]
fn placement_survives_either_browser_choice_for_later_revocation() -> Result<()> {
    both_choices(
        "browser_placements",
        None,
        json!([OWNER, ID, MACHINE, INSTANCE, 1, 2]),
    )
}

#[test]
fn retirement_slot_survives_either_registry_choice() -> Result<()> {
    let mut receipt = serde_json::to_value(Receipt {
        account_id: account(),
        ..Receipt::default()
    })?;
    receipt["retirement"] = json!({"operation_id":"wipe","before_revision":1});
    both_choices(
        "provider_account_operations",
        None,
        json!([
            OWNER,
            retirement_slot(&account(), MACHINE),
            "wipe",
            receipt.to_string()
        ]),
    )
}

#[tokio::test]
async fn later_reset_survives_both_choices_without_a_revision_change() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    let key = share_key(OWNER, ID);
    store
        .execute_for_test(&format!(
            "INSERT INTO provider_account_registries VALUES('{OWNER}',1,'{}')",
            accounts(1, true, false)
        ))
        .await?;
    store.execute_for_test(&format!(
        "INSERT INTO provider_browser_shares VALUES('{OWNER}','{ID}','{}','test',1,1,NULL,NULL)",key.as_str()
    )).await?;
    store
        .begin_share_reset(OWNER, (ID, 1), (MACHINE, 0), ("reset-a", 20))
        .await?
        .map_err(anyhow::Error::msg)?;
    let main = Tables::read_main(&store).await?;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            assert_eq!(finish_reset::<Fake>(tx, OWNER, ID, "reset-a", false)?, None);
            Ok(())
        })
        .await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            begin_profile_reset(tx, OWNER, (ID, 1), (MACHINE, 0), "reset-b", 30, |_| false)
        })
        .await?;
    let home = handle
        .read(async { bail!("unexpected Main") }, Tables::read)
        .await?;
    let table = "provider_browser_shares";
    assert_eq!(
        main["provider_account_registries"],
        home["provider_account_registries"]
    );
    assert_eq!(main[table][0][5], home[table][0][5]);
    assert_ne!(main[table][0][7], home[table][0][7]);
    for (selected, other) in [(&main, &home), (&home, &main)] {
        let mut joined = selected.clone();
        reconcile_owners(&mut joined, other, &BTreeSet::new())?;
        assert_eq!(joined[table], home[table]);
        check_displaced(&main, &home, &joined)?;
    }
    Ok(())
}

#[test]
fn reset_ties_follow_owner_selection_and_unreadable_text_wins() -> Result<()> {
    let table = "provider_browser_shares";
    let snapshot_with = |operation: &str| -> Result<Rows> {
        let mut rows = snapshot(OWNER, 1);
        rows.get_mut(table).unwrap()[0][7] = json!(serde_json::to_string(&PendingReset {
            operation_id: operation.into(),
            machine_id: MACHINE.into(),
            expected_profile_revision: 0,
            started_ms: 20,
            released: Vec::new(),
        })?);
        Ok(rows)
    };
    let main = snapshot_with("reset-a")?;
    let mut home = snapshot_with("reset-b")?;
    for (selected, other) in [(&main, &home), (&home, &main)] {
        for replace in [BTreeSet::new(), BTreeSet::from([OWNER.to_owned()])] {
            let mut joined = selected.clone();
            reconcile_owners(&mut joined, other, &replace)?;
            assert_eq!(&joined, if replace.is_empty() { selected } else { other });
            check_displaced(&main, &home, &joined)?;
        }
    }
    home.get_mut(table).unwrap()[0][7] = json!(" unreadable reset ");
    for (selected, other) in [(&main, &home), (&home, &main)] {
        let mut joined = selected.clone();
        reconcile_owners(&mut joined, other, &BTreeSet::new())?;
        assert_eq!(joined, home);
        check_losses(&main, &home, &joined);
        assert!(Tables::copy(&home).is_err());
    }
    Ok(())
}
