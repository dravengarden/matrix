use std::{fs, os::unix::fs::PermissionsExt as _};

use super::*;

async fn dispute(root: &Path) -> (Vec<Value>, Vec<Value>) {
    let snapshot = root.join("older");
    let home = {
        let start = Start::new(root).await;
        start.seed().await;
        let at = crate::store::sqlite::now_ms() - 1000;
        let db = start.main();
        db.execute(&format!("UPDATE {EVENTS} SET occurred_at_ms=?"), [at])
            .unwrap();
        db.execute("VACUUM INTO ?", [snapshot.to_str().unwrap()])
            .unwrap();
        drop(db);
        start.there().await;
        let mut later = event();
        later.sequence = 2;
        later.model = "model name[1m] @ v2".into();
        later.agent = "task-runner".into();
        later.occurred_at_ms = at + 1;
        later.schema_version = 4;
        later.search_requests = Some(3);
        start
            .store
            .ingest_provider_usage("sample", &later.producer_id, std::slice::from_ref(&later))
            .await
            .unwrap();
        start.ledger.read(Usage::read).unwrap().events
    };
    // One changed event with the same key and one event found only in Home.
    Connection::open(&snapshot)
        .unwrap()
        .execute(&format!("UPDATE {EVENTS} SET output_tokens=17"), [])
        .unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(root.join(format!("main.sqlite{suffix}")));
    }
    fs::rename(snapshot, root.join("main.sqlite")).unwrap();
    let start = Start::new(root).await;
    start.start().await;
    assert_eq!(start.store.usage_place().await, DomainPlace::Lost);
    let main = Usage::read_main(&start.store).await.unwrap().events;
    assert_eq!(main.len(), 1);
    assert_eq!(home.len(), 2);
    assert_eq!(home[1]["model"], "model name[1m] @ v2");
    assert_eq!(home[1]["agent"], "task-runner");
    assert_ne!(main[0], home[0]);
    (main, home)
}

fn evidence(root: &Path, keep: Keep, rows: &(Vec<Value>, Vec<Value>), count: usize) {
    let directory = root.join("home/before-choices");
    assert_eq!(
        fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let files = fs::read_dir(directory)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(files.len(), count);
    for file in files {
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let text = fs::read_to_string(file.path()).unwrap();
        let copy: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(copy["domain"], "usage");
        assert_eq!(copy["keep"], json!(keep));
        assert_eq!(copy["main"]["events"], json!(rows.0));
        assert_eq!(copy["home"]["events"], json!(rows.1));
        assert!(!text.contains("test-key"));
        assert!(!text.contains("\"account\""));
    }
}

async fn counted(store: &Store, keep: Keep) {
    let summary = store
        .provider_usage_summary("deepseek", 30, 30)
        .await
        .unwrap();
    let (requests, tokens) = if keep == Keep::Main { (1, 17) } else { (2, 8) };
    assert_eq!(summary["summary"]["requests"], requests);
    assert_eq!(summary["summary"]["outputTokens"], tokens);
}

#[tokio::test]
async fn full_usage_evidence_never_enters_totals() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rows = dispute(root).await;
        {
            let start = Start::new(root).await;
            start.start().await;
            choose(&start, keep).await;
            evidence(root, keep, &rows, 1);
            counted(&start.store, keep).await;
        }
        let start = Start::new(root).await;
        start.start().await;
        counted(&start.store, keep).await;
    }
}

#[tokio::test]
async fn failed_usage_evidence_write_prevents_either_choice() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rows = dispute(root).await;
        let start = Start::new(root).await;
        start.start().await;
        let store = &start.store;
        let before = store.usage_doubt().await.unwrap().unwrap();
        let blocked = root.join("home/before-choices");
        fs::write(&blocked, b"not a directory").unwrap();
        let result = store
            .settle_usage(keep, before["accept"].as_str().unwrap())
            .await;
        assert!(result.unwrap_err().to_string().contains("keep a copy"));
        assert_eq!(store.usage_doubt().await.unwrap().unwrap(), before);
        assert_eq!(store.usage_place().await, DomainPlace::Lost);
        assert_eq!(Usage::read_main(store).await.unwrap().events, rows.0);
        assert_eq!(start.ledger.read(Usage::read).unwrap().events, rows.1);
        fs::remove_file(blocked).unwrap();
        choose(&start, keep).await;
        evidence(root, keep, &rows, 1);
        counted(store, keep).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_after_usage_evidence_requires_a_choice() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rows = dispute(root).await;
        fs::write(
            root.join("choice"),
            if keep == Keep::Main { "main" } else { "home" },
        )
        .unwrap();
        kill(root, "after the evidence is durable");
        evidence(root, keep, &rows, 1);
        let start = Start::new(root).await;
        start.start().await;
        let store = &start.store;
        assert_eq!(store.usage_place().await, DomainPlace::Lost);
        assert!(store.last_choice::<Usage>().await.unwrap().is_none());
        assert!(
            store
                .provider_usage_summary("deepseek", 30, 30)
                .await
                .is_err()
        );
        choose(&start, keep).await;
        evidence(root, keep, &rows, 2);
        counted(store, keep).await;
    }
}

#[tokio::test]
async fn unrecognized_or_sensitive_usage_evidence_refuses_settlement() {
    use crate::store::ledger_place::Settle;
    let dir = tempfile::tempdir().unwrap();
    let start = Start::new(dir.path()).await;
    start.seed_main().await;
    let rows = Usage::read_main(&start.store).await.unwrap();
    assert!(Usage::copy(&rows).is_ok());
    for (key, value) in [
        ("credential", json!("private")),
        ("account_fingerprint", json!("Bearer private")),
        ("model", json!("invalid\nmodel")),
        ("gateway_build", json!({"token":"private"})),
    ] {
        let mut unsafe_rows = rows.clone();
        unsafe_rows.events[0][key] = value;
        assert!(Usage::copy(&unsafe_rows).is_err());
    }
}
