use super::*;
use crate::store::provider_accounts::{browser_shares, legacy_cards};

const OWNER: &str = "owner";

async fn sqlite_store(dir: &tempfile::TempDir) -> Store {
    let store = Store::connect(
        &format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("standalone.db").display()
        ),
        dir.path().join("artifacts"),
    )
    .await
    .unwrap();
    store.migrate().await.unwrap();
    store
}

async fn postgres_store(dir: &tempfile::TempDir) -> Store {
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL gate required");
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
}

fn new(id: &str) -> NewBrowser {
    NewBrowser {
        browser_id: id.to_owned(),
        label: format!("Browser {id}"),
        machine_id: "ovh".to_owned(),
        instance_id: format!("b-{id}"),
        start_url: Some("https://example.com/".to_owned()),
        folder_id: None,
        position: 1,
    }
}

fn done(result: Mutated) -> StandaloneBrowser {
    match result {
        Mutated::Done(value) => serde_json::from_value(value).unwrap(),
        other => panic!("not applied: {other:?}"),
    }
}

#[test]
fn the_browser_key_is_domain_separated_from_shares_and_legacy_cards() {
    let key = browser_key(OWNER, "brw-abc123");
    assert_eq!(key, browser_key(OWNER, "brw-abc123"));
    assert_ne!(key, browser_key(OWNER, "brw-abc124"));
    assert_ne!(key, browser_key("other", "brw-abc123"));
    // The same input under the share and legacy domains never collides.
    assert_ne!(key, browser_shares::share_key(OWNER, "brw-abc123"));
    assert_ne!(key, legacy_cards::browser_key(OWNER, "brw-abc123"));
    let parsed = uuid::Uuid::parse_str(key.as_str()).unwrap();
    assert_eq!(parsed.get_version_num(), 8);
    assert!(!key.is_default());
}

#[test]
fn the_revoke_operation_id_is_derived_from_the_deletion() {
    let id = revoke_operation_id(OWNER, "brw-abc123", 5);
    assert!(id.starts_with("sbrv-") && id.len() == 21);
    assert_eq!(id, revoke_operation_id(OWNER, "brw-abc123", 5));
    assert_ne!(id, revoke_operation_id(OWNER, "brw-abc123", 6));
    assert_ne!(id, revoke_operation_id(OWNER, "brw-abc124", 5));
    assert!(browser_id_valid("brw-abc123"));
    assert!(!browser_id_valid("brw-ABC123"));
    assert!(!browser_id_valid("sess-abc123"));
}

async fn lifecycle(store: &Store) {
    let created = done(
        store
            .create_standalone_browser(OWNER, ("op-1", "h1"), &new("brw-aaaaaa"), 10)
            .await
            .unwrap(),
    );
    assert_eq!(created.revision, 1);
    // A replay answers the receipt; another request under the id is refused.
    assert_eq!(
        done(
            store
                .create_standalone_browser(OWNER, ("op-1", "h1"), &new("brw-aaaaaa"), 11)
                .await
                .unwrap()
        ),
        created
    );
    assert_eq!(
        store
            .create_standalone_browser(OWNER, ("op-1", "h2"), &new("brw-bbbbbb"), 11)
            .await
            .unwrap(),
        Mutated::Refused("operation_reused")
    );
    // Revision-checked rename.
    let update = Update {
        label: Some("Docs".into()),
        ..Update::default()
    };
    assert!(matches!(
        store
            .update_standalone_browser(OWNER, ("op-2", "h"), ("brw-aaaaaa", 7), &update, 12)
            .await
            .unwrap(),
        Mutated::Conflict(_)
    ));
    let renamed = done(
        store
            .update_standalone_browser(OWNER, ("op-3", "h"), ("brw-aaaaaa", 1), &update, 12)
            .await
            .unwrap(),
    );
    assert_eq!((renamed.label.as_str(), renamed.revision), ("Docs", 2));
    // The start page is claimed exactly once.
    assert!(
        store
            .claim_standalone_start_navigation(OWNER, "brw-aaaaaa", 13)
            .await
            .unwrap()
    );
    assert!(
        !store
            .claim_standalone_start_navigation(OWNER, "brw-aaaaaa", 14)
            .await
            .unwrap()
    );
    resets(store).await;
    deletion(store, &update).await;
    limit(store).await;
}

/// One Clear data request at a time, settled only by its own id.
async fn resets(store: &Store) {
    assert!(
        store
            .begin_standalone_browser_reset(OWNER, "brw-aaaaaa", ("sbrs-1", 0))
            .await
            .unwrap()
            .is_ok()
    );
    assert!(
        store
            .begin_standalone_browser_reset(OWNER, "brw-aaaaaa", ("sbrs-1", 0))
            .await
            .unwrap()
            .is_ok()
    );
    assert_eq!(
        store
            .begin_standalone_browser_reset(OWNER, "brw-aaaaaa", ("sbrs-2", 0))
            .await
            .unwrap()
            .err(),
        Some("browser_busy")
    );
    store
        .settle_standalone_browser_reset(OWNER, "brw-aaaaaa", "sbrs-2", Some(9))
        .await
        .unwrap();
    assert!(
        store
            .standalone_browser(OWNER, "brw-aaaaaa")
            .await
            .unwrap()
            .unwrap()
            .pending_reset_request_id
            .is_some()
    );
    assert_eq!(store.standalone_browsers_pending().await.unwrap().len(), 1);
    store
        .settle_standalone_browser_reset(OWNER, "brw-aaaaaa", "sbrs-1", Some(1))
        .await
        .unwrap();
    let row = store
        .standalone_browser(OWNER, "brw-aaaaaa")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.pending_reset_request_id, row.profile_revision),
        (None, 1)
    );
}

/// The deletion fence: derived revoke id, refuses updates, kept until the
/// matching revocation is confirmed.
async fn deletion(store: &Store, update: &Update) {
    let deleting = done(
        store
            .begin_standalone_browser_delete(OWNER, ("op-4", "h"), ("brw-aaaaaa", 2), 20)
            .await
            .unwrap(),
    );
    assert_eq!(deleting.deleting_ms, Some(20));
    let revoke = deleting.revoke_operation_id.clone().unwrap();
    assert_eq!(revoke, revoke_operation_id(OWNER, "brw-aaaaaa", 20));
    assert_eq!(
        store
            .update_standalone_browser(OWNER, ("op-5", "h"), ("brw-aaaaaa", 3), update, 21)
            .await
            .unwrap(),
        Mutated::Refused("browser_deleting")
    );
    assert_eq!(
        store
            .begin_standalone_browser_reset(OWNER, "brw-aaaaaa", ("sbrs-3", 1))
            .await
            .unwrap()
            .err(),
        Some("browser_deleting")
    );
    assert!(
        !store
            .claim_standalone_start_navigation(OWNER, "brw-aaaaaa", 22)
            .await
            .unwrap()
    );
    assert_eq!(
        store.standalone_browsers_on_machine("ovh").await.unwrap(),
        vec![(OWNER.to_owned(), "brw-aaaaaa".to_owned())]
    );
    assert!(
        !store
            .finish_standalone_browser_delete(OWNER, "brw-aaaaaa", "sbrv-other")
            .await
            .unwrap()
    );
    assert!(
        store
            .finish_standalone_browser_delete(OWNER, "brw-aaaaaa", &revoke)
            .await
            .unwrap()
    );
    assert!(
        store
            .standalone_browser(OWNER, "brw-aaaaaa")
            .await
            .unwrap()
            .is_none()
    );
}

/// The per-owner limit (the fixture's earlier browser was deleted).
async fn limit(store: &Store) {
    for index in 0..MAX_BROWSERS {
        let id = format!("brw-{index:06}");
        done(
            store
                .create_standalone_browser(OWNER, (&format!("fill-{index}"), "h"), &new(&id), 30)
                .await
                .unwrap(),
        );
    }
    assert_eq!(
        store
            .create_standalone_browser(OWNER, ("fill-over", "h"), &new("brw-zzzzzz"), 31)
            .await
            .unwrap(),
        Mutated::Refused("browser_limit")
    );
    assert!(store.standalone_browsers("other").await.unwrap().is_empty());
}

#[tokio::test]
async fn standalone_browsers_are_receipted_fenced_and_limited() {
    let dir = tempfile::tempdir().unwrap();
    lifecycle(&sqlite_store(&dir).await).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_standalone_browsers_are_receipted_fenced_and_limited() {
    let dir = tempfile::tempdir().unwrap();
    lifecycle(&postgres_store(&dir).await).await;
}
