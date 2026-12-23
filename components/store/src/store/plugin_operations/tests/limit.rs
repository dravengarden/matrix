//! Only open uninstalls count against the limit of the journal.
use super::*;

async fn fill(store: &Store, count: i64, phase: &str) {
    let rows: Vec<_> = (0..count)
        .map(|row| {
            format!(
                "('{phase}-{row}','service-test','hawk','{phase}-{row}','{{}}','','{phase}',{row}+1,{row}+1)"
            )
        })
        .collect();
    for rows in rows.chunks(400) {
        store
            .execute_for_test(&format!(
                "INSERT INTO plugin_uninstall_operations \
                 (operation_id, service_id, machine_id, plugin_id, intent, intent_sha256, phase, \
                  created_at_ms, updated_at_ms) VALUES {}",
                rows.join(",")
            ))
            .await
            .unwrap();
    }
}

async fn contract(store: &Store) {
    store.migrate().await.unwrap();
    // History alone is longer than the limit.
    for phase in ["completed", "compensated", "aborted"] {
        fill(store, MAX_OPERATIONS / 2, phase).await;
    }
    fill(store, MAX_OPERATIONS - 1, "needs_attention").await;
    let last = fixture("last");
    store.begin_plugin_uninstall(&last).await.unwrap();

    let mut next = fixture("next");
    next.plugin_id = "next".into();
    let error = store.begin_plugin_uninstall(&next).await.unwrap_err();
    assert!(error.is::<UninstallPreEffectRefusal>());
    assert!(error.to_string().contains("capacity exhausted"));
    let id = &next.operation_id;
    assert_eq!(store.plugin_uninstall_operation(id).await.unwrap(), None);

    // The end of one operation makes room.
    store
        .advance_plugin_uninstall(&last.operation_id, Phase::Prepared, Phase::Aborted, None)
        .await
        .unwrap();
    store.begin_plugin_uninstall(&next).await.unwrap();
}

async fn check(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    contract(&store).await;
}

#[tokio::test]
async fn sqlite_only_open_uninstalls_fill_the_journal() {
    check("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_only_open_uninstalls_fill_the_journal() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    check(&url).await;
}
