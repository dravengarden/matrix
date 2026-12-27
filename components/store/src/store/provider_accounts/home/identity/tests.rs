use super::super::{Domain, Settle, handle::Handle, transfer};
use super::*;
use crate::store::{
    ledger_place::choice_tests::{move_out, start},
    provider_accounts::Change,
};
use anyhow::bail;
use serde_json::json;

struct Fake;
impl Operations for Fake {
    fn registry(db: &Connection, owner: &str) -> Result<Option<(i64, String)>> {
        Ok(db
            .query_row(
                "SELECT revision,value FROM core_account_registry_rows WHERE owner_user_id=?",
                [owner],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
}

fn method(provider: &str) -> Option<SignedMethod> {
    (provider == "codex").then(|| SignedMethod {
        provider: provider.into(),
        vendor: "openai".into(),
        kind: "subscription",
        schema: "signed-v1".into(),
    })
}

fn accounts() -> Registry {
    let mut registry = Registry::default();
    for label in ["leaf", "root"] {
        registry
            .apply(&Change::Create {
                provider_id: "codex".into(),
                label: label.into(),
            })
            .unwrap();
    }
    for a in &mut registry.accounts {
        a.identity_fingerprint = Some("test-hash".into());
    }
    registry
}

fn seed_metadata(tx: &Tx<'_>, owner: &str, registry: &Registry) -> Result<()> {
    tx.execute(
        "INSERT INTO core_account_registry_rows VALUES(?,?,?)",
        (owner, registry.revision, serde_json::to_string(registry)?),
    )?;
    for account in &registry.accounts {
        let id = account.id.as_str();
        let signed = method("codex").unwrap();
        assert_eq!(
            link_account::<Fake>(tx, owner, registry.revision, account, &signed)?,
            Outcome::Deferred
        );
        let m = Metadata {
            vendor: "openai".into(),
            kind: "subscription".into(),
            schema: signed.schema.clone(),
            custody: "machine_native".into(),
            lifecycle: "ready".into(),
            version: 1,
            scope: "codex".into(),
            fingerprint: account.identity_fingerprint.clone(),
            agent_use: None,
        };
        project(tx, owner, id, &m, false)?;
        set_agent_use(tx, owner, id, Some("deny"))?;
        project(tx, owner, id, &m, false)?;
        assert_eq!(
            metadata(tx, owner, id)?.unwrap().agent_use.as_deref(),
            Some("deny")
        );
    }
    Ok(())
}

fn seed(tx: &Tx<'_>, owner: &str, registry: &Registry) -> Result<()> {
    seed_metadata(tx, owner, registry)?;
    for account in &registry.accounts {
        let signed = method("codex").unwrap();
        assert_eq!(
            link_account::<Fake>(tx, owner, registry.revision + 1, account, &signed)?,
            Outcome::Retry
        );
        assert_eq!(
            link_account::<Fake>(tx, owner, registry.revision, account, &signed)?,
            Outcome::Linked
        );
        assert_eq!(
            link_account::<Fake>(tx, owner, registry.revision, account, &signed)?,
            Outcome::Complete
        );
    }
    Ok(())
}

fn link(db: &Connection, owner: &str, r: &Registry) -> Result<IdentityChange> {
    let groups = account_groups::<Fake>(db, owner, r, method)?;
    let a = &groups[r.accounts[0].id.as_str()];
    let b = &groups[r.accounts[1].id.as_str()];
    Ok(IdentityChange {
        operation_id: "link".into(),
        member: a.identity_id.clone(),
        primary: b.identity_id.clone(),
        member_revision: a.revision,
        primary_revision: b.revision,
        registry_revision: r.revision,
        unlink: false,
        confirmed: true,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn links_and_verified_pools_are_owner_scoped_and_round_trip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    let r = accounts();
    let id = r.accounts[0].id.as_str().to_owned();
    handle
        .write(async { bail!("unexpected Main") }, move |tx| {
            for owner in ["one", "two"] {
                seed(tx, owner, &r)?;
                let c = link(tx, owner, &r)?;
                change_identity::<Fake>(tx, owner, &c, || true, method)?;
                change_identity::<Fake>(tx, owner, &c, || true, method)?;
                assert_eq!(identity_revision(tx, owner, &id)?, 2);
                for _ in 0..2 {
                    record_verified_pool(tx, owner, &id, "tokens", 7, "vendor:pool")?;
                }
                let group = &account_groups::<Fake>(tx, owner, &r, method)?[&id];
                assert_eq!(group.primary_identity_id.as_ref(), Some(&c.primary));
                assert_eq!(group.quota_pool_ids.len(), 2);
                assert_eq!(entitlements(tx, owner)?[&id], group.entitlement_id);
            }
            assert_ne!(entitlements(tx, "one")?[&id], entitlements(tx, "two")?[&id]);
            assert_ne!(
                verified_pools(tx, "one", &id, 7)?["tokens"],
                verified_pools(tx, "two", &id, 7)?["tokens"]
            );
            assert!(verified_pools(tx, "one", &id, 8)?.is_empty());
            detach_revoked(tx, "one", &id, "stop")?;
            detach_revoked(tx, "one", &id, "stop")?;
            assert_eq!(identity_revision(tx, "one", &id)?, 3);
            assert_eq!(identity_revision(tx, "two", &id)?, 2);
            Ok(())
        })
        .await?;
    let snapshot = handle
        .read(async { bail!("unexpected Main") }, Tables::read)
        .await?;
    assert_eq!(snapshot["identity_link_operations"].len(), 3);
    let projection = Tables::copy(&snapshot)?;
    assert!(!projection.to_string().contains("test-hash"));
    assert_eq!(
        projection["identity_link_operations"],
        json!(snapshot["identity_link_operations"])
    );
    assert_eq!(snapshot["identity_links"].len(), 1);
    drop(handle);
    store.return_domain::<Tables>(&ledger).await?;
    assert_eq!(Tables::read_main(&store).await?, snapshot);
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let again = Handle::acquire(&store).await?;
    assert_eq!(
        again
            .read(async { bail!("unexpected Main") }, Tables::read)
            .await?,
        snapshot
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_links_conflicting_retries_and_failed_pool_writes_roll_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    let r = accounts();
    let owner = "one";
    let id = r.accounts[0].id.as_str().to_owned();
    let c = handle
        .write(async { bail!("unexpected Main") }, move |tx| {
            seed(tx, owner, &r)?;
            let c = link(tx, owner, &r)?;
            change_identity::<Fake>(tx, owner, &c, || true, method)?;
            record_verified_pool(tx, owner, &id, "tokens", 7, "vendor:pool")?;
            Ok((c, id))
        })
        .await?;
    let (c, id) = c;
    let before = handle
        .read(async { bail!("unexpected Main") }, Tables::read)
        .await?;
    for case in 0..6 {
        let mut change: IdentityChange = serde_json::from_value(serde_json::to_value(&c)?)?;
        let id = id.clone();
        let failed = handle
            .write(async { bail!("unexpected Main") }, move |tx| {
                set_agent_use(tx, owner, &id, Some("allow"))?;
                match case {
                    0 => return record_verified_pool(tx, owner, &id, "tokens", 7, "vendor:other"),
                    1 => {
                        return ensure_entitlement(
                            tx,
                            owner,
                            "missing",
                            "openai",
                            "subscription",
                            "label",
                        )
                        .map(drop);
                    }
                    2 => change.unlink = true,
                    3 => change.operation_id = "stale".into(),
                    4 => {
                        change.operation_id = "new".into();
                        change.registry_revision += 1;
                    }
                    _ => {}
                }
                change_identity::<Fake>(tx, owner, &change, || case != 5, method)
            })
            .await;
        assert!(failed.is_err(), "case {case}");
        assert_eq!(
            handle
                .read(async { bail!("unexpected Main") }, Tables::read)
                .await?,
            before
        );
    }
    Ok(())
}

/// Both snapshots are valid. Choosing individual higher revisions would
/// leave the entitlement pointing to an identity absent from the winner.
fn snapshot(left: bool) -> Rows {
    let mut rows: Rows = TABLES
        .iter()
        .map(|t| (t.name.to_owned(), Vec::new()))
        .collect();
    for owner in ["a", "b", "tie"] {
        let newer = left == (owner == "a") && owner != "tie";
        let revision = if newer { 2 } else { 1 };
        let child = if newer { 1 } else { 8 };
        let id = if left { "left" } else { "right" };
        let registry = json!({"accounts":[],"revision":revision,"defaults":{}});
        for (name, row) in [
            (
                "provider_account_registries",
                json!([owner, revision, registry.to_string()]),
            ),
            (
                "account_metadata",
                json!([
                    owner,
                    "member",
                    "v",
                    "subscription",
                    "schema",
                    "portable",
                    "ready",
                    1,
                    id,
                    null,
                    null
                ]),
            ),
            (
                "identities",
                json!([owner, id, "v", null, "private label", "member", child]),
            ),
            (
                "identities",
                json!([owner, "root", "v", null, id, "root", child]),
            ),
            (
                "entitlements",
                json!([owner, "ent", id, "v", "subscription", "member", child]),
            ),
            ("provider_accounts", json!([owner, "member", "ent"])),
            ("identity_links", json!([owner, id, "root", "v"])),
            ("quota_pools", json!([owner, id, "ent", "meter", child])),
            (
                "quota_observation_pools",
                json!([owner, id, "meter", 1, "private evidence"]),
            ),
            (
                "identity_link_operations",
                json!([
                    owner,
                    id,
                    owner,
                    json!({"operation_id":id,"member":id,"primary":"root","member_revision":1,"primary_revision":1,"registry_revision":1,"unlink":false,"confirmed":true}).to_string(),
                    id,
                    "root",
                    "committed"
                ]),
            ),
        ] {
            rows.get_mut(name)
                .unwrap()
                .push(row.as_array().unwrap().clone());
        }
    }
    for t in TABLES {
        rows.get_mut(t.name)
            .unwrap()
            .sort_by_cached_key(|r| t.key(r));
    }
    rows
}

fn check_private_copy(main: &Rows, home: &Rows) -> Result<()> {
    use super::super::CoreTables as _;
    use crate::store::ledger_place::copies;
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir()?;
    let path = copies::write_copy(
        dir.path(),
        Tables::NAME,
        json!({
            "at_ms": 1, "main": Tables::copy(main)?, "home": Tables::copy(home)?
        }),
    )?;
    assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
    let saved: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    for (side, rows) in [("main", main), ("home", home)] {
        assert_eq!(saved[side], json!(rows));
    }
    Ok(())
}

#[tokio::test]
async fn either_choice_keeps_complete_owner_groups_and_identifies_the_other_rows() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _ledger) = start::<Tables>(dir.path()).await;
    let db = store.sqlite();
    let left = snapshot(true);
    let right = snapshot(false);
    for (selected, other, newer) in [(&left, &right, "b"), (&right, &left, "a")] {
        let mut groups = selected.clone();
        let replace = BTreeSet::from([newer.to_owned()]);
        reconcile_owners(&mut groups, other, &replace)?;
        for name in GROUP {
            for (owner, source) in [("a", &left), ("b", &right), ("tie", selected)] {
                assert!(
                    groups[name]
                        .iter()
                        .filter(|r| r[0] == owner)
                        .eq(source[name].iter().filter(|r| r[0] == owner)),
                    "{owner} {name}"
                );
            }
        }
        // Exercise the shared registry and journal merge separately from
        // this hook. The foundation integrates the three modules together.
        let mut joined = Tables::join(selected.clone(), Some(other), &())?;
        for name in GROUP {
            joined.insert(name.into(), groups.remove(name).unwrap());
        }
        assert_eq!(joined["identity_link_operations"].len(), 6);
        let mut tx = db.pool.begin().await?;
        transfer::replace(&mut tx, &joined).await?;
        tx.commit().await?;
        assert_eq!(Tables::read_main(&store).await?, joined);
        check_private_copy(selected, other)?;
        let loss = Tables::loses(&joined, &[selected, other]);
        for (side, source) in [selected, other].into_iter().enumerate() {
            for table in GROUP {
                for (row, value) in source[table].iter().enumerate() {
                    let named = json!({"side":side,"table":table,"row":row});
                    assert_eq!(
                        loss.as_array().unwrap().contains(&named),
                        !joined[table].contains(value)
                    );
                }
            }
        }
        assert!(!loss.to_string().contains("private"));
        let mut repeated = joined.clone();
        reconcile_owners(&mut repeated, other, &replace)?;
        assert_eq!(repeated, joined);
    }
    Ok(())
}

#[test]
fn a_missing_group_table_refuses_recovery() {
    let mut other = snapshot(true);
    other.remove("identity_links");
    assert!(reconcile_owners(&mut snapshot(false), &other, &BTreeSet::new()).is_err());
}

#[test]
fn a_portable_mark_without_a_revision_change_keeps_the_selected_graph() -> Result<()> {
    let mut registry = accounts();
    let mut before = snapshot(true);
    let mut after = snapshot(false);
    for (rows, marked) in [(&mut before, false), (&mut after, true)] {
        registry.accounts[0].portable_credentials = marked;
        rows.insert(
            "provider_account_registries".into(),
            vec![vec![
                json!("tie"),
                json!(registry.revision),
                json!(serde_json::to_string(&registry)?),
            ]],
        );
        for table in GROUP {
            rows.get_mut(table).unwrap().retain(|row| row[0] == "tie");
        }
    }
    // The shared settlement merges the mark. Neither owner group is newer.
    for (selected, other) in [(&before, &after), (&after, &before)] {
        let mut joined = selected.clone();
        reconcile_owners(&mut joined, other, &BTreeSet::new())?;
        assert_eq!(joined, *selected);
    }
    Ok(())
}

#[test]
fn an_unselected_only_owner_stays_in_the_copy_and_each_lost_row_is_named() -> Result<()> {
    let other = snapshot(true);
    let mut kept = other.clone();
    for rows in kept.values_mut() {
        rows.retain(|row| row[0] != "a");
    }
    reconcile_owners(&mut kept, &other, &BTreeSet::new())?;
    let losses = Tables::loses(&kept, &[&kept, &other]);
    check_private_copy(&kept, &other)?;
    for table in GROUP {
        assert!(kept[table].iter().all(|row| row[0] != "a"));
        for (index, _) in other[table]
            .iter()
            .enumerate()
            .filter(|(_, row)| row[0] == "a")
        {
            assert!(
                losses
                    .as_array()
                    .unwrap()
                    .contains(&json!({"table":table,"row":index,"side":1}))
            );
        }
    }
    assert!(!losses.to_string().contains("private"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_inconsistent_middle_account_rolls_back_only_its_own_link() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle
        .write(async { bail!("unexpected Main") }, |tx| {
            let mut r = accounts();
            r.apply(&Change::Create {
                provider_id: "codex".into(),
                label: "third".into(),
            })
            .unwrap();
            let owner = "one";
            seed_metadata(tx, owner, &r)?;
            let bad = r.accounts[1].id.as_str();
            tx.execute(
                "INSERT INTO core_account_registry_identities VALUES(?,?,?,NULL,?,?,1)",
                (owner, mint_m("idn"), "another", "label", bad),
            )?;
            let signed = method("codex").unwrap();
            let mut outcomes = Vec::new();
            for a in &r.accounts {
                let before = Tables::read(tx)?;
                outcomes.push(link_account::<Fake>(tx, owner, r.revision, a, &signed)?);
                if a.id.as_str() == bad {
                    assert_eq!(Tables::read(tx)?, before);
                }
            }
            assert_eq!(
                outcomes,
                [Outcome::Linked, Outcome::Inconsistent, Outcome::Linked]
            );
            assert_eq!(account_groups::<Fake>(tx, owner, &r, method)?.len(), 2);
            Ok(())
        })
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_or_mismatched_registries_hide_groups_and_retry_links() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle.write(async { bail!("unexpected Main") }, |tx| {
        let r = accounts();
        seed(tx, "one", &r)?;
        let change = link(tx, "one", &r)?;
        tx.execute("UPDATE core_account_registry_rows SET revision=revision+1 WHERE owner_user_id='one'", [])?;
        let before = Tables::read(tx)?;
        for owner in ["missing","one"] {
            assert!(account_groups::<Fake>(tx, owner, &r, method)?.is_empty());
            assert_eq!(link_account::<Fake>(tx, owner, r.revision, &r.accounts[0], &method("codex").unwrap())?, Outcome::Retry);
            assert!(change_identity::<Fake>(tx, owner, &change, || true, method).is_err());
        }
        assert_eq!(Tables::read(tx)?, before);
        Ok(())
    }).await
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_entitlement_is_returned_without_repairing_an_incomplete_group() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, ledger) = start::<Tables>(dir.path()).await;
    move_out::<Tables>(dir.path(), &store, &ledger).await;
    let handle = Handle::acquire(&store).await?;
    handle.write(async { bail!("unexpected Main") }, |tx| {
        let owner = "one";
        let r = accounts();
        seed(tx, owner, &r)?;
        let account = &r.accounts[0];
        let id = account.id.as_str();
        let existing = entitlements(tx, owner)?[id].clone();
        assert_eq!(tx.execute("DELETE FROM core_account_registry_quota_pools WHERE owner_user_id=? AND entitlement_id=?", (owner,&existing))?,1);
        let before = Tables::read(tx)?;
        for vendor in ["custom", "openai"] {
            assert_eq!(ensure_entitlement(tx, owner, id, vendor, "subscription", "name")?, existing);
        }
        assert_eq!(link_account::<Fake>(tx, owner, r.revision, account, &method("codex").unwrap())?, Outcome::Inconsistent);
        assert_eq!(Tables::read(tx)?, before);
        Ok(())
    }).await
}
