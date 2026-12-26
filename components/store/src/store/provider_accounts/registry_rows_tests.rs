use super::*;

const OWNER: &str = "6f776e65720000000000000000000000";
const OTHER: &str = "6f746865720000000000000000000000";

fn registry(revision: i64) -> Registry {
    Registry {
        revision,
        ..Registry::default()
    }
}

macro_rules! in_one_transaction {
    ($db:expr) => {{
        let mut tx = sql::begin(&$db.pool).await.unwrap();
        // Without a registry nothing is locked, and nothing is made up.
        assert!(!tx.lock_registry(OWNER).await.unwrap());
        assert_eq!(tx.registry_row(OWNER).await.unwrap(), None);
        assert_eq!(tx.registry_row_for_change(OWNER).await.unwrap(), None);
        assert_eq!(tx.lock_registry_at(OWNER, 0).await.unwrap(), None);
        let missing = RegistryRow::found(None).unwrap_err();
        assert!(matches!(missing, Error::RowNotFound));

        tx.create_registry(OWNER, &registry(3)).await.unwrap();
        tx.create_registry(OTHER, &registry(8)).await.unwrap();
        assert!(tx.lock_registry(OWNER).await.unwrap());
        assert_eq!(tx.lock_registry_at(OWNER, 2).await.unwrap(), None);
        let locked = tx.lock_registry_at(OWNER, 3).await.unwrap();
        assert_eq!(locked, tx.registry_row(OWNER).await.unwrap());
        assert_eq!(locked, tx.registry_row_for_change(OWNER).await.unwrap());
        assert_eq!(locked.unwrap().registry().unwrap(), registry(3));

        tx.save_registry(OWNER, &registry(4)).await.unwrap();
        let saved = RegistryRow::found(tx.registry_row(OWNER).await.unwrap()).unwrap();
        assert_eq!(
            (saved.revision, saved.registry().unwrap()),
            (4, registry(4))
        );
        sql::commit(tx).await.unwrap();

        // One owner has one registry.
        let mut tx = sql::begin(&$db.pool).await.unwrap();
        tx.open_registry(OWNER).await.unwrap();
        let same = tx.registry_row(OWNER).await.unwrap().unwrap();
        assert_eq!((same.revision, same.registry().unwrap()), (4, registry(4)));
        tx.open_registry("new").await.unwrap();
        let empty = tx.registry_row("new").await.unwrap().unwrap();
        assert_eq!(empty.registry().unwrap(), registry(0));
        assert_eq!(empty.revision, 0);
        assert!(tx.create_registry(OWNER, &registry(0)).await.is_err());
        tx.rollback().await.unwrap();
    }};
}

async fn contract(store: &Store) {
    match &store.backend {
        StorageBackend::Postgres(db) => in_one_transaction!(db),
        StorageBackend::Sqlite(db) => in_one_transaction!(db),
    }
    let stored = store.account_registry(OWNER).await.unwrap().unwrap();
    assert_eq!(
        (stored.revision, stored.registry().unwrap()),
        (4, registry(4))
    );
    assert_eq!(store.account_registry("nobody").await.unwrap(), None);
    assert_eq!(store.registry_owners().await.unwrap(), [OTHER, OWNER]);
    let all = store.stored_registries().await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1], (OWNER.to_owned(), stored.value));
}

async fn opened(url: &str) -> (Store, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    (store, root)
}

#[tokio::test]
async fn sqlite_registry_rows() {
    let (store, _root) = opened("sqlite::memory:").await;
    contract(&store).await;
}

/// The two reads that lock really keep others out until the transaction ends.
#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_registry_rows() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    let (store, _root) = opened(&url).await;
    contract(&store).await;
    let StorageBackend::Postgres(db) = &store.backend else {
        panic!("not PostgreSQL");
    };
    for how in ["lock", "open", "lock at", "read for change", "read"] {
        let mut first = sql::begin(&db.pool).await.unwrap();
        match how {
            "lock" => assert!(first.lock_registry(OWNER).await.unwrap()),
            "open" => first.open_registry(OWNER).await.unwrap(),
            "lock at" => assert!(first.lock_registry_at(OWNER, 4).await.unwrap().is_some()),
            "read for change" => {
                assert!(
                    first
                        .registry_row_for_change(OWNER)
                        .await
                        .unwrap()
                        .is_some()
                );
            }
            _ => assert!(first.registry_row(OWNER).await.unwrap().is_some()),
        }
        let mut second = sql::begin(&db.pool).await.unwrap();
        sql::query("SET LOCAL lock_timeout='200ms'")
            .execute(&mut *second)
            .await
            .unwrap();
        // Another owner is free, and a plain read never waits.
        assert!(second.lock_registry(OTHER).await.unwrap(), "{how}");
        assert!(second.registry_row(OWNER).await.unwrap().is_some(), "{how}");
        assert_eq!(
            second.lock_registry(OWNER).await.is_ok(),
            how == "read",
            "{how}"
        );
        second.rollback().await.unwrap();
        first.rollback().await.unwrap();
    }
}
