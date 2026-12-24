//! The main Store and the ledger put back from different backups. No pinned
//! document goes because its session is missing without a purge.
use super::*;
use crate::store::session_pinned_docs::{SessionPinnedDoc, restored::CODE};

fn files(dir: &Path) -> [std::path::PathBuf; 2] {
    [dir.join("main.sqlite"), state(dir).join("home.sqlite3")]
}

/// A consistent copy of both, as a backup makes it.
fn backup(dir: &Path, name: &str) {
    let to = dir.join(name);
    std::fs::create_dir(&to).unwrap();
    for file in files(dir) {
        let copy = to.join(file.file_name().unwrap());
        let db = Connection::open(&file).unwrap();
        db.execute("VACUUM INTO ?", [copy.to_str().unwrap()])
            .unwrap();
    }
}

fn restore(dir: &Path, main: Option<&str>, ledger: Option<&str>) {
    for (file, from) in files(dir).into_iter().zip([main, ledger]) {
        let Some(from) = from else { continue };
        for end in ["", "-wal", "-shm"] {
            let mut path = file.clone().into_os_string();
            path.push(end);
            let _ = std::fs::remove_file(path);
        }
        std::fs::copy(dir.join(from).join(file.file_name().unwrap()), &file).unwrap();
    }
}

/// A start that a refusal does not stop.
async fn start(dir: &Path) -> (Store, OpenedHomeAdmission, anyhow::Result<()>) {
    let store = store(dir).await;
    store.locate_pins(Some(state(dir))).await.unwrap();
    let home = open(dir).await;
    let ledger = home.service.ledger().await.unwrap();
    let connected = store.connect_pins(&ledger, pin_commands(&home.service));
    let connected = connected.await;
    (store, home, connected)
}

async fn pin(store: &Store, session: &str, title: &str) -> SessionPinnedDoc {
    let input = input(title);
    store
        .create_or_update_pinned_doc(OWNERS[0], session, None, &input, title, 1)
        .await
        .unwrap()
}

fn stored(dir: &Path) -> Vec<Vec<String>> {
    rows(
        &state(dir).join("home.sqlite3"),
        "SELECT id, coalesce(session,'-'), document FROM core_pins_documents ORDER BY id",
    )
}

fn refused(error: &anyhow::Error) {
    assert_eq!(error.root_cause().to_string(), CODE);
    assert!(error.to_string().contains("home-domains"), "{error}");
}

/// The documents of a session that the older main Store does not know stay,
/// whatever runs, until a person has accepted exactly their loss.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_main_store_removes_no_pinned_document() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (first, home) = with_session(dir).await;
    let known = pin(&first, "one", "known").await;
    backup(dir, "early");
    add_session(&first, "two").await;
    let goes = pin(&first, "two", "goes").await;
    let kept = pin(&first, "two", "kept").await;
    let promote = PinnedDocPlacementUpdate {
        promoted_to_sidebar: Some(true),
        ..PinnedDocPlacementUpdate::default()
    };
    let kept = first
        .update_pinned_doc_placement(OWNERS[0], &kept.id, &promote, 2)
        .await
        .unwrap();
    drop((first, home));
    backup(dir, "late");
    let before = stored(dir);
    assert_eq!(before.len(), 3);

    restore(dir, Some("early"), None);
    for _ in 0..2 {
        let (store, _home, connected) = start(dir).await;
        refused(&connected.unwrap_err());
        for answer in [
            store.get_pinned_doc(OWNERS[0], &known.id).await.map(drop),
            store
                .list_session_pinned_docs(OWNERS[0], "one")
                .await
                .map(drop),
            store
                .create_or_update_pinned_doc(OWNERS[0], "one", None, &input("new"), "new", 3)
                .await
                .map(drop),
            store.purge_expired_unpinned_docs(i64::MAX).await.map(drop),
            store.forget_pins_of_purged_sessions().await,
        ] {
            refused(&answer.unwrap_err());
        }
        let wrong = store.settle_pins("another").await.unwrap_err();
        assert!(wrong.to_string().contains("look at them again"));
        assert_eq!(stored(dir), before);
    }

    // The file that belongs to the ledger loses nothing.
    restore(dir, Some("late"), None);
    let (store, home, connected) = start(dir).await;
    connected.unwrap();
    assert_eq!(store.pins_difference().await.unwrap(), None);
    store.forget_pins_of_purged_sessions().await.unwrap();
    assert_eq!(stored(dir), before);
    drop((store, home));

    restore(dir, Some("early"), None);
    let (store, home, _) = start(dir).await;
    let shown = store.pins_difference().await.unwrap().unwrap();
    let mut expected = vec![
        json!({"id": goes.id, "owner": OWNERS[0], "session": "two", "title": "goes", "stays": false}),
        json!({"id": kept.id, "owner": OWNERS[0], "session": "two", "title": "kept", "stays": true}),
    ];
    expected.sort_by_key(|doc| doc["id"].as_str().unwrap().to_owned());
    assert_eq!(shown["documents"], json!(expected));
    store
        .settle_pins(shown["accept"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(store.pins_difference().await.unwrap(), None);
    drop((store, home));
    let (store, _home, connected) = start(dir).await;
    connected.unwrap();
    let get = async |id: &str| store.get_pinned_doc(OWNERS[0], id).await.unwrap();
    assert_eq!(get(&known.id).await, Some(known.clone()));
    assert_eq!(get(&goes.id).await, None);
    assert_eq!(get(&kept.id).await.unwrap().session_id, None);
}

/// The note of a purge stays, so an older ledger hears of it again.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_ledger_forgets_the_purged_sessions_again() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (first, home) = with_session(dir).await;
    let gone = pin(&first, "one", "gone").await;
    backup(dir, "early");
    first.delete_session("one").await.unwrap();
    assert_eq!(first.purge_deleted(-1).await.unwrap(), 1);
    first.forget_pins_of_purged_sessions().await.unwrap();
    assert_eq!(stored(dir).len(), 0);
    drop((first, home));

    restore(dir, None, Some("early"));
    assert_eq!(stored(dir).len(), 1);
    let (store, _home, connected) = start(dir).await;
    connected.unwrap();
    let found = store.get_pinned_doc(OWNERS[0], &gone.id).await.unwrap();
    assert_eq!(found, None);
}
