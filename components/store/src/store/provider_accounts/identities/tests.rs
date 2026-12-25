//! Verified-by: req-v2e001 on both SQL engines.
use super::*;
use crate::store::provider_accounts::{Change, Mutation, MutationResult};
use std::collections::BTreeSet;

fn method(provider: &str) -> Option<Method> {
    (provider == "codex").then(|| Method {
        kind: CredentialKind::Subscription,
        schema: "signed-v1".into(),
    })
}

async fn seed(store: &Store, owner: &str, count: usize) -> Registry {
    let mut registry = Registry::default();
    for i in 0..count {
        let label = if i == 2 { "Snow Leopard" } else { "Personal" };
        registry
            .apply(&Change::Create {
                provider_id: "codex".into(),
                label: label.into(),
            })
            .unwrap();
    }
    registry.accounts[0].enabled = false;
    for a in registry.accounts.iter_mut().skip(3).take(8) {
        a.identity_fingerprint = Some(crate::digest::hex_sha256(a.id.as_str().as_bytes()));
    }
    both!(store, db, {
        sql::query("INSERT INTO provider_account_registries VALUES ($1,$2,$3)")
            .bind(owner)
            .bind(registry.revision)
            .bind(serde_json::to_string(&registry).unwrap())
            .execute(&db.pool)
            .await
            .unwrap();
        for a in &registry.accounts {
            sql::query("INSERT INTO account_metadata(owner_user_id,account_id,vendor,kind,credential_schema,custody,credential_lifecycle,identity_version,identity_scope,fingerprint)
                VALUES ($1,$2,'openai','subscription','signed-v1','machine_native',$3,1,'codex',$4)")
                .bind(owner).bind(a.id.as_str()).bind(a.metadata_lifecycle()).bind(&a.identity_fingerprint).execute(&db.pool).await.unwrap();
        }
    });
    registry
}

async fn predecessor(store: &Store) {
    fn before(mut m: sqlx::migrate::Migrator, version: i64) -> sqlx::migrate::Migrator {
        m.migrations =
            std::borrow::Cow::Owned(m.iter().filter(|v| v.version < version).cloned().collect());
        m.set_ignore_missing(true);
        m
    }
    match &store.backend {
        StorageBackend::Postgres(db) => before(sqlx::migrate!("../../migrations"), 136)
            .run(&db.pool)
            .await
            .unwrap(),
        StorageBackend::Sqlite(db) => before(sqlx::migrate!("../../migrations/sqlite"), 109)
            .run(&db.pool)
            .await
            .unwrap(),
    }
}

async fn seed_binding(store: &Store, account: &Account) {
    store.execute_for_test("INSERT INTO users (id,username,password_algo,password_hash) VALUES ('o','o','fixture','fixture')").await.unwrap();
    let mut session = crate::store::fixtures::session("bound");
    session.owner_user_id = Some("o".into());
    session.provider_account_id = account.id.clone();
    store.insert_session(&session).await.unwrap();
    store.execute_for_test("INSERT INTO provider_native_generations SELECT 'o',provider_account_id,'fixture',17 FROM session_agents WHERE session_id='bound'").await.unwrap();
}

async fn binding_digest(store: &Store) -> String {
    let facts: (String, String, Option<i64>, Option<String>, i64) = both!(store, db, {
        sql::query_as("SELECT a.provider_account_id,a.provider_generation_digest,a.provider_auth_generation,
            CAST(a.execution_binding AS TEXT),g.generation FROM session_agents a
            JOIN provider_native_generations g ON g.account_id=a.provider_account_id AND g.owner_user_id='o'
            WHERE a.session_id='bound' AND a.agent_no=1")
            .fetch_one(&db.pool).await.unwrap()
    });
    crate::digest::hex_sha256(&serde_json::to_vec(&facts).unwrap())
}

async fn contract(store: &Store) {
    store.migrate().await.unwrap();
    let registry = seed(store, "o", 101).await;
    let other = seed(store, "second", 1).await;
    seed_binding(store, &registry.accounts[2]).await;
    let before = binding_digest(store).await;
    let original = serde_json::to_string(&registry).unwrap();
    store.execute_for_test("INSERT INTO provider_accounts(owner_user_id,account_id) SELECT owner_user_id,account_id FROM account_metadata WHERE owner_user_id='o' LIMIT 1").await.unwrap();
    assert!(
        store
            .account_groups("o", &registry, method)
            .await
            .unwrap()
            .is_empty()
    );
    let (a, b) = tokio::join!(
        store.backfill_account_groups("o", method),
        store.backfill_account_groups("o", method)
    );
    assert_eq!(a.unwrap().linked + b.unwrap().linked, 101);
    let groups = store.account_groups("o", &registry, method).await.unwrap();
    assert_eq!(groups.len(), 101);
    assert_eq!(
        groups
            .values()
            .map(|g| &g.identity_id)
            .collect::<BTreeSet<_>>()
            .len(),
        101
    );
    assert_eq!(
        groups
            .values()
            .map(|g| &g.entitlement_id)
            .collect::<BTreeSet<_>>()
            .len(),
        101
    );
    assert_eq!(
        groups
            .values()
            .flat_map(|g| &g.quota_pool_ids)
            .collect::<BTreeSet<_>>()
            .len(),
        101
    );
    for a in &registry.accounts {
        assert_eq!(groups[a.id.as_str()].handle.as_ref(), Some(&a.label));
    }
    assert_eq!(
        store.backfill_account_groups("o", method).await.unwrap(),
        Report {
            complete: 101,
            ..Report::default()
        }
    );
    assert_eq!(
        store.account_groups("o", &registry, method).await.unwrap(),
        groups
    );
    let raw: String = both!(store, db, {
        sql::query_scalar("SELECT value FROM provider_account_registries WHERE owner_user_id='o'")
            .fetch_one(&db.pool)
            .await
            .unwrap()
    });
    assert_eq!(raw, original);
    assert_eq!(binding_digest(store).await, before);
    assert_eq!(
        store
            .backfill_account_groups("second", method)
            .await
            .unwrap()
            .linked,
        1
    );
    assert!(
        store
            .account_groups("second", &registry, method)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .account_groups("o", &other, method)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(store.execute_for_test("UPDATE provider_accounts SET entitlement_id=(SELECT entitlement_id FROM entitlements WHERE owner_user_id='second') WHERE owner_user_id='o'").await.is_err());
    rollback_and_reupgrade(store, registry, other, groups).await;
}

async fn rollback_and_reupgrade(
    store: &Store,
    registry: Registry,
    other: Registry,
    groups: BTreeMap<String, Group>,
) {
    predecessor(store).await;
    let animal = &registry.accounts[2];
    let rename = Mutation {
        expected_revision: registry.revision,
        change: Change::Rename {
            id: animal.id.clone(),
            label: "New label".into(),
        },
    };
    assert!(matches!(
        store
            .mutate_provider_accounts("o", "rename", &rename)
            .await
            .unwrap(),
        MutationResult::Applied(_)
    ));
    assert!(matches!(
        store
            .link_account("o", registry.revision, animal, &method("codex").unwrap())
            .await
            .unwrap(),
        Outcome::Retry
    ));
    store.migrate().await.unwrap();
    let current = store.provider_accounts("o").await.unwrap();
    assert_eq!(current.accounts[2].label, "New label");
    assert_eq!(
        store.account_groups("o", &current, method).await.unwrap(),
        groups
    );
    overlay_contract(store, &current).await;
    credential_cas(store, &current).await;
    revocation_race(store).await;
    revocation_detachments(store).await;
    store
        .execute_for_test("DELETE FROM account_metadata WHERE owner_user_id='second'")
        .await
        .unwrap();
    assert!(
        store
            .account_groups("second", &other, method)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .backfill_account_groups("second", method)
            .await
            .unwrap()
            .deferred,
        1
    );
}

#[tokio::test]
async fn sqlite_backfill_rollback_and_owner_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect_without_template(
        &format!("sqlite://{}", dir.path().join("db").display()),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    contract(&store).await;
    store.close_for_test().await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres"]
async fn postgres_identity_backfill_rollback_and_owner_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect_without_template(
        &std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap(),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    contract(&store).await;
    store.close_for_test().await;
}

#[tokio::test]
async fn sqlite_interrupt_each_write_then_resume_and_reject_conflicting_links() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect_without_template(
        &format!("sqlite://{}", dir.path().join("db").display()),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();
    let registry = seed(&store, "o", 2).await;
    let StorageBackend::Sqlite(db) = &store.backend else {
        panic!()
    };
    // Install once. Pooled SQLite connections can cache schema names across
    // DROP/CREATE, so choose the failure point with ordinary fixture data.
    store
        .execute_for_test("CREATE TABLE interruption (step INTEGER)")
        .await
        .unwrap();
    let writes = [
        "INSERT ON provider_accounts",
        "INSERT ON identities",
        "INSERT ON entitlements",
        "INSERT ON quota_pools",
        "UPDATE ON provider_accounts",
    ];
    for (step, write) in writes.iter().enumerate() {
        store
            .execute_for_test(&format!(
                "CREATE TRIGGER interrupt_{step} AFTER {write}
            WHEN EXISTS (SELECT 1 FROM interruption WHERE step={step})
            BEGIN SELECT RAISE(ABORT,'interrupted'); END"
            ))
            .await
            .unwrap();
    }
    for step in 0..writes.len() {
        store
            .execute_for_test(&format!("INSERT INTO interruption VALUES ({step})"))
            .await
            .unwrap();
        let error = store
            .backfill_account_groups("o", method)
            .await
            .unwrap_err();
        assert!(format!("{error:#}").contains("interrupted"));
        store
            .execute_for_test("DELETE FROM interruption")
            .await
            .unwrap();
        let count:i64=sql::query_scalar("SELECT (SELECT count(*) FROM provider_accounts)+(SELECT count(*) FROM identities)+(SELECT count(*) FROM entitlements)+(SELECT count(*) FROM quota_pools)").fetch_one(&db.pool).await.unwrap();
        assert_eq!(count, 0);
    }
    store.execute_for_test("UPDATE account_metadata SET credential_schema='' WHERE account_id=(SELECT MIN(account_id) FROM account_metadata)").await.unwrap();
    let first = store.backfill_account_groups("o", method).await.unwrap();
    assert_eq!((first.linked, first.deferred), (1, 1));
    store
        .execute_for_test("UPDATE account_metadata SET credential_schema='signed-v1'")
        .await
        .unwrap();
    assert_eq!(
        store
            .backfill_account_groups("o", method)
            .await
            .unwrap()
            .linked,
        1
    );
    store.execute_for_test("UPDATE provider_accounts SET entitlement_id=(SELECT MIN(entitlement_id) FROM entitlements)").await.unwrap();
    let report = store.backfill_account_groups("o", method).await.unwrap();
    assert_eq!((report.complete, report.inconsistent), (1, 1));
    assert_eq!(
        store
            .account_groups("o", &registry, method)
            .await
            .unwrap()
            .len(),
        1
    );
    store.close_for_test().await;
}

async fn credential_cas(store: &Store, registry: &Registry) {
    let id = registry.accounts[1].id.clone();
    let bind = Mutation {
        expected_revision: registry.revision,
        change: Change::BindIdentity {
            id: id.clone(),
            provider_id: "codex".into(),
            identity: crate::provider_account::NativeIdentity {
                authority: "native-fixture".into(),
                subject: "fixture".into(),
                tenant: None,
            },
        },
    };
    store
        .execute_for_test(
            "UPDATE provider_accounts SET entitlement_id=NULL WHERE owner_user_id='o'",
        )
        .await
        .unwrap();
    let (update, scan) = tokio::join!(
        store.mutate_provider_accounts("o", "bind", &bind),
        store.backfill_account_groups("o", method)
    );
    assert!(matches!(update.unwrap(), MutationResult::Applied(_)));
    scan.unwrap();
    let after = store.provider_accounts("o").await.unwrap();
    assert_eq!(after.revision, registry.revision + 1);
    assert!(after.accounts[1].identity_fingerprint.is_some());
    assert_eq!(
        store
            .account_groups("o", &after, method)
            .await
            .unwrap()
            .len(),
        101
    );
    assert!(matches!(
        store
            .mutate_provider_accounts("o", "stale", &bind)
            .await
            .unwrap(),
        MutationResult::Conflict(_)
    ));
}

// Verified-by: req-v2p601, req-v2p602. Run in the rollback fixture on both stores.
async fn overlay_contract(store: &Store, registry: &Registry) {
    let original = store.account_groups("o", registry, method).await.unwrap();
    let member = &original[registry.accounts[3].id.as_str()];
    let primary = &original[registry.accounts[4].id.as_str()];
    let mut change = IdentityChange {
        operation_id: "link".into(),
        member: member.identity_id.clone(),
        primary: primary.identity_id.clone(),
        member_revision: member.revision,
        primary_revision: primary.revision,
        registry_revision: registry.revision,
        unlink: false,
        confirmed: true,
    };
    assert!(
        store
            .change_identity("o", &change, || false, method)
            .await
            .is_err()
    );
    assert!(
        store
            .change_identity("second", &change, || true, method)
            .await
            .is_err()
    );
    assert!(
        store
            .change_identity("o", &change, || true, |_| None)
            .await
            .is_err()
    );
    let before = binding_digest(store).await;
    let (one, two) = tokio::join!(
        store.change_identity("o", &change, || true, method),
        store.change_identity("o", &change, || true, method)
    );
    one.unwrap();
    two.unwrap();
    let linked = store.account_groups("o", registry, method).await.unwrap();
    let leaf = &linked[registry.accounts[3].id.as_str()];
    assert_eq!(leaf.primary_identity_id.as_ref(), Some(&change.primary));
    assert_eq!(leaf.revision, member.revision + 1);
    assert_eq!(leaf.entitlement_id, member.entitlement_id);
    change.operation_id = "detach".into();
    change.unlink = true;
    assert!(
        store
            .change_identity("o", &change, || true, method)
            .await
            .is_err()
    );
    change.primary_revision += 1;
    change.member_revision += 1;
    let chain = IdentityChange {
        operation_id: "chain".into(),
        member: change.primary.clone(),
        primary: original[registry.accounts[5].id.as_str()]
            .identity_id
            .clone(),
        member_revision: change.primary_revision,
        primary_revision: 1,
        registry_revision: registry.revision,
        unlink: false,
        confirmed: true,
    };
    let (detach, reparent) = tokio::join!(
        store.change_identity("o", &change, || true, method),
        store.change_identity("o", &chain, || true, method)
    );
    detach.unwrap();
    // The root either still has a leaf or has already advanced its revision.
    assert!(reparent.is_err());
    assert_eq!(before, binding_digest(store).await);
    let restored = store.account_groups("o", registry, method).await.unwrap();
    assert!(restored.values().all(|g| g.primary_identity_id.is_none()));
    assert_eq!(
        restored[registry.accounts[3].id.as_str()].revision,
        member.revision + 2
    );
    pools_contract(store, registry).await;
}

async fn pools_contract(store: &Store, registry: &Registry) {
    let mut keys = Vec::new();
    for i in [3, 4] {
        let account = registry.accounts[i].id.as_str();
        store
            .record_verified_pool("o", account, "gemini", 123, "openai:shared")
            .await
            .unwrap();
        assert!(
            store
                .record_verified_pool("o", account, "gemini", 123, "conflict")
                .await
                .is_err()
        );
        assert!(
            store
                .verified_pools("second", account, 123)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .verified_pools("o", account, 124)
                .await
                .unwrap()
                .is_empty()
        );
        keys.push(store.verified_pools("o", account, 123).await.unwrap());
    }
    assert_eq!(keys[0], keys[1]);
    assert_eq!(keys[0].len(), 1);
}

async fn revocation_race(store: &Store) {
    let registry = store.provider_accounts("o").await.unwrap();
    let original = store.account_groups("o", &registry, method).await.unwrap();
    let account = &registry.accounts[5];
    let member = &original[account.id.as_str()];
    let primary = &original[registry.accounts[4].id.as_str()];
    let change = IdentityChange {
        operation_id: "race-link".into(),
        member: member.identity_id.clone(),
        primary: primary.identity_id.clone(),
        member_revision: member.revision,
        primary_revision: primary.revision,
        registry_revision: registry.revision,
        unlink: false,
        confirmed: true,
    };
    let revoke = Mutation {
        expected_revision: registry.revision,
        change: Change::BeginRevocation {
            id: account.id.clone(),
        },
    };
    let (link, revoked) = tokio::join!(
        store.change_identity("o", &change, || true, method),
        store.mutate_provider_accounts("o", "race-revoke", &revoke)
    );
    assert!(matches!(revoked.unwrap(), MutationResult::Applied(_)));
    let after = store.provider_accounts("o").await.unwrap();
    let visible = store.account_groups("o", &after, method).await.unwrap();
    assert!(!visible.contains_key(account.id.as_str()));
    let audited: i64 = both!(store, db, {
        sql::query_scalar("SELECT COUNT(*) FROM identity_link_operations WHERE owner_user_id='o' AND operation_id='race-link'")
            .fetch_one(&db.pool).await.unwrap()
    });
    assert_eq!(audited, i64::from(link.is_ok()));
    let retry = IdentityChange {
        operation_id: "after-revoke".into(),
        registry_revision: after.revision,
        ..change
    };
    assert!(
        store
            .change_identity("o", &retry, || true, method)
            .await
            .is_err()
    );
}

async fn link_pair(store: &Store, leaf: usize, root: usize) {
    let registry = store.provider_accounts("o").await.unwrap();
    let groups = store.account_groups("o", &registry, method).await.unwrap();
    let member = &groups[registry.accounts[leaf].id.as_str()];
    let primary = &groups[registry.accounts[root].id.as_str()];
    let change = IdentityChange {
        operation_id: format!("join-{leaf}-{root}"),
        member: member.identity_id.clone(),
        primary: primary.identity_id.clone(),
        member_revision: member.revision,
        primary_revision: primary.revision,
        registry_revision: registry.revision,
        unlink: false,
        confirmed: true,
    };
    store
        .change_identity("o", &change, || true, method)
        .await
        .unwrap();
}

async fn revocation_detachments(store: &Store) {
    link_pair(store, 6, 7).await;
    link_pair(store, 8, 7).await;
    for (revoked, survivors, count) in [(6, vec![7], 1_i64), (7, vec![8, 9], 2)] {
        let registry = store.provider_accounts("o").await.unwrap();
        let before = store.account_groups("o", &registry, method).await.unwrap();
        let operation = format!("detach-{revoked}");
        let mutation = Mutation {
            expected_revision: registry.revision,
            change: Change::BeginRevocation {
                id: registry.accounts[revoked].id.clone(),
            },
        };
        for _ in 0..2 {
            assert!(matches!(
                store
                    .mutate_provider_accounts("o", &operation, &mutation)
                    .await
                    .unwrap(),
                MutationResult::Applied(_)
            ));
        }
        let current = store.provider_accounts("o").await.unwrap();
        let after = store.account_groups("o", &current, method).await.unwrap();
        for index in survivors {
            let id = registry.accounts[index].id.as_str();
            assert_eq!(after[id].revision, before[id].revision + 1);
            assert!(after[id].primary_identity_id.is_none());
        }
        let audited: i64 = both!(store, db, {
            sql::query_scalar("SELECT COUNT(*) FROM identity_link_operations WHERE owner_user_id='o' AND actor='o' AND result='committed' AND request LIKE $1 AND before_id<>after_id")
                .bind(format!("%{operation}%")).fetch_one(&db.pool).await.unwrap()
        });
        assert_eq!(audited, count);
        if revoked == 6 {
            link_pair(store, 9, 7).await;
        }
    }
    link_pair(store, 8, 9).await;
}
