//! Store fixtures for storage contracts. A contract is an `async fn(&Store)`;
//! a thin `sqlite_*` test opens the fixture and runs it.

use crate::store::Store;

/// A migrated store plus the directory that owns its artifacts. Dropping it
/// closes the pool before the directory is removed.
pub(super) struct TestStore {
    pub(super) store: Store,
    _root: tempfile::TempDir,
}

/// An in-memory SQLite store.
pub(super) async fn sqlite() -> TestStore {
    open("sqlite::memory:").await
}

/// A SQLite store in a file, as a Service has it.
pub(super) async fn sqlite_file() -> TestStore {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("main.sqlite3");
    open_in(root, &format!("sqlite://{}?mode=rwc", file.display())).await
}

async fn open(url: &str) -> TestStore {
    open_in(tempfile::tempdir().unwrap(), url).await
}

async fn open_in(root: tempfile::TempDir, url: &str) -> TestStore {
    let store = Store::connect_without_template(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    TestStore { store, _root: root }
}
