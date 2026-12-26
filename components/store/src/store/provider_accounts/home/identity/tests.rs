use super::super::{Domain, Settle, handle::Handle, transfer};
use super::*;
use crate::store::{
    StorageBackend,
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

fn seed(tx: &Tx<'_>, owner: &str, registry: &Registry) -> Result<()> {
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
                    "{ \"extra\": 1 }",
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

#[tokio::test]
async fn either_choice_keeps_complete_owner_groups_and_identifies_the_other_rows() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, _ledger) = start::<Tables>(dir.path()).await;
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("expected SQLite")
    };
    let left = snapshot(true);
    let right = snapshot(false);
    for (selected, other) in [(&left, &right), (&right, &left)] {
        let mut groups = selected.clone();
        reconcile(&mut groups, other)?;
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
            let copy = Tables::copy(source)?;
            assert_eq!(copy, serde_json::to_value(source)?);
        }
        assert!(!loss.to_string().contains("private"));
        let mut repeated = joined.clone();
        reconcile(&mut repeated, other)?;
        assert_eq!(repeated, joined);
    }
    Ok(())
}

#[test]
fn missing_tables_and_same_revision_disagreements_cannot_be_guessed() {
    let mut other = snapshot(true);
    other.remove("identity_links");
    assert!(reconcile(&mut snapshot(false), &other).is_err());
    let mut other = snapshot(true);
    other.get_mut("provider_account_registries").unwrap()[0][2] = json!("private");
    let error = reconcile(&mut snapshot(true), &other)
        .unwrap_err()
        .to_string();
    assert!(error.contains("selected row 0 and other row 0"));
    assert!(!error.contains("private"));
}
