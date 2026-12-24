//! The same answers from both backends, and from the ledger.
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    ledger_format::INCIDENTS,
    store::{
        DiagnosticLogFilter, RuntimeIncident, RuntimeIncidentWrite, StorageBackend, Store,
        observed_sql as sql,
    },
};

const T: i64 = 1_900_000_000_000;

fn incident(id: &str, at: i64, session: Option<&str>, detail: Value) -> RuntimeIncidentWrite {
    RuntimeIncidentWrite {
        id: id.into(),
        occurred_at_ms: at,
        source: "controller".into(),
        classification: "worker_lost".into(),
        severity: "warning".into(),
        state: "active".into(),
        summary: "a summary".into(),
        fingerprint: "f".into(),
        session_id: session.map(Into::into),
        client_id: None,
        machine_id: None,
        trace_id: None,
        build: None,
        evidence_start_ms: at - 5,
        evidence_end_ms: at + 5,
        detail,
    }
}

async fn one(store: &Store, id: &str) -> RuntimeIncident {
    let all = store.runtime_incidents(500).await.unwrap();
    all.into_iter().find(|row| row.id == id).unwrap()
}

async fn ids(store: &Store, limit: i64) -> Vec<String> {
    let rows = store.runtime_incidents(limit).await.unwrap();
    rows.into_iter().map(|row| row.id).collect()
}

async fn contract(url: &str) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect(url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    same_answers(&store).await;
}

async fn same_answers(store: &Store) {
    assert!(store.runtime_incidents(10).await.unwrap().is_empty());

    // A repeat joins the details and extends the evidence. Nothing else changes.
    let first = incident("a\0b", T, None, json!({"kept": 1, "text": "x\0y"}));
    store.upsert_runtime_incident(&first).await.unwrap();
    let mut again = incident("ab", T + 9, None, json!({"text": null, "new": [2]}));
    again.severity = "critical".into();
    again.evidence_end_ms = T + 1;
    store.upsert_runtime_incident(&again).await.unwrap();
    let row = one(store, "ab").await;
    assert_eq!(row.detail, json!({"kept": 1, "text": null, "new": [2]}));
    assert_eq!((row.occurred_at_ms, row.evidence_end_ms), (T, T + 5));
    assert_eq!(
        (row.severity.as_str(), row.state.as_str()),
        ("warning", "active")
    );
    assert_eq!((row.recovered_at_ms, row.recovery_outcome), (None, None));

    for (id, before, after, joined) in [
        ("lists", json!([1]), json!([2]), json!([1, 2])),
        (
            "into-list",
            json!([1]),
            json!({"a": 2}),
            json!([1, {"a": 2}]),
        ),
        (
            "onto-list",
            json!({"a": 1}),
            json!([2]),
            json!([{"a": 1}, 2]),
        ),
        ("scalars", json!(1), json!("b"), json!([1, "b"])),
    ] {
        for detail in [before, after] {
            let write = incident(id, T - 100, None, detail);
            store.upsert_runtime_incident(&write).await.unwrap();
        }
        assert_eq!(one(store, id).await.detail, joined, "{id}");
    }

    // Newest first, and never without a limit.
    let newest = incident("newest", T + 100, Some("gone"), json!({}));
    store.upsert_runtime_incident(&newest).await.unwrap();
    assert_eq!(ids(store, 2).await, ["newest", "ab"]);
    assert_eq!(ids(store, 0).await, ["newest"]);
    assert_eq!(ids(store, i64::MAX).await.len(), 6);

    // The end of an outage concerns active rows of the Controller only.
    let mut worker = incident("worker", T, Some("gone"), json!({}));
    worker.source = "worker".into();
    let mut failed = incident("failed", T, Some("gone"), json!({}));
    failed.state = "failed".into();
    let other = incident("other", T, Some("else"), json!({}));
    for write in [&worker, &failed, &other] {
        store.upsert_runtime_incident(write).await.unwrap();
    }
    let recover = || store.recover_runtime_incident("gone", 1, T + 500, "back");
    assert_eq!(recover().await.unwrap(), 1);
    assert_eq!(recover().await.unwrap(), 0);
    let row = one(store, "newest").await;
    assert_eq!(row.state, "recovered");
    assert_eq!(row.recovered_at_ms, Some(T + 500));
    assert_eq!(row.recovery_outcome.as_deref(), Some("back"));
    for (id, state) in [
        ("worker", "active"),
        ("failed", "failed"),
        ("other", "active"),
    ] {
        assert_eq!(one(store, id).await.state, state, "{id}");
    }

    // Its event can come again after a later crash, which stays open.
    for (id, seq) in [("before", 7), ("after", 9)] {
        let crash = incident(id, T - 200, Some("again"), json!({"lifecycle_seq": seq}));
        store.upsert_runtime_incident(&crash).await.unwrap();
    }
    let recover = || store.recover_runtime_incident("again", 8, T + 500, "back");
    assert_eq!(recover().await.unwrap(), 1);
    assert_eq!(recover().await.unwrap(), 0);
    assert_eq!(one(store, "before").await.state, "recovered");
    assert_eq!(one(store, "after").await.state, "active");

    let filter = DiagnosticLogFilter {
        since_ms: T,
        until_ms: T + 100,
        kinds: Vec::new(),
        severities: Vec::new(),
        states: Vec::new(),
        agents: Vec::new(),
        session_ref: None,
        cursor_ms: None,
        cursor_id: None,
        limit: 20,
    };
    let logs = store.diagnostic_logs(&filter).await.unwrap();
    assert_eq!(logs.len(), 5);
    assert!(
        logs.iter()
            .all(|log| log.title.eq_ignore_ascii_case("worker lost")),
        "{logs:?}"
    );
    let detail = store.diagnostic_log_detail("runtime:ab").await.unwrap();
    assert_eq!(detail.unwrap().summary, "a summary");
    let none = store.diagnostic_log_detail("runtime:none").await.unwrap();
    assert!(none.is_none());
}

#[tokio::test]
async fn sqlite_runtime_incident_contract() {
    contract("sqlite::memory:").await;
}

async fn main_store(dir: &Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite3").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

fn ledger(dir: &Path) -> Ledger {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    Ledger::start(HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap())
}

fn floor(dir: &Path, reader: u32) -> PathBuf {
    let path = dir.join("floor.json");
    let text = json!({"schema": 1, "readerSchema": reader}).to_string();
    std::fs::write(&path, text).unwrap();
    path
}

/// The move of a later release.
async fn move_out(store: &Store, ledger: &Ledger, dir: &Path, reader: u32) -> anyhow::Result<()> {
    let floor = floor(dir, reader);
    store
        .move_incidents_for_test(&dir.join("home"), ledger, &floor)
        .await
}

/// What a start does.
async fn start(store: &Store, home: Option<(&Path, &Ledger)>) {
    let path = home.map(|(path, _)| path.to_owned());
    store.locate_incidents(path).await.unwrap();
    if let Some((_, ledger)) = home {
        store.connect_incidents(ledger).await.unwrap();
    }
}

#[tokio::test]
async fn the_ledger_answers_like_the_main_store() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    move_out(&store, &ledger, dir.path(), INCIDENTS)
        .await
        .unwrap();
    same_answers(&store).await;
    let left: i64 = main_rows(&store).await;
    assert_eq!(left, 0, "nothing was written to the main Store");
}

async fn main_rows(store: &Store) -> i64 {
    let StorageBackend::Sqlite(db) = &store.backend else {
        panic!("not SQLite")
    };
    sql::query_scalar("SELECT count(*) FROM runtime_incidents")
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

/// Everything the readers of incidents get.
async fn answers(store: &Store) -> String {
    let mut listed = store.runtime_incidents(500).await.unwrap();
    listed.sort_by(|a, b| a.id.cmp(&b.id));
    let received: Vec<_> = store
        .incidents_received(0, i64::MAX, (-1, ""), 500)
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.received_ms, row.occurred_ms, row.id, row.classification))
        .collect();
    format!("{listed:?} {received:?}")
}

#[tokio::test]
async fn the_move_and_the_way_back_keep_every_incident() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    for (id, detail) in [("a", json!({"text": "\"é"})), ("b", json!([1, 2.5]))] {
        let write = incident(id, T, Some("gone"), detail);
        store.upsert_runtime_incident(&write).await.unwrap();
    }
    store
        .recover_runtime_incident("gone", 1, T + 1, "back")
        .await
        .unwrap();
    let open = incident("c", T + 9, Some("gone"), json!({}));
    store.upsert_runtime_incident(&open).await.unwrap();
    let before = answers(&store).await;

    // Neither this release nor a host without the floor moves anything.
    let home = dir.path().join("home");
    start(&store, Some((&home, &ledger))).await;
    let allowed = floor(dir.path(), INCIDENTS);
    let this = store.move_incidents(&home, &ledger, &allowed);
    let host = move_out(&store, &ledger, dir.path(), INCIDENTS - 1);
    for refused in [this.await, host.await] {
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("rollback_release_unverified"));
    }
    assert_eq!(answers(&store).await, before);
    store.upsert_runtime_incident(&open).await.unwrap();
    assert_eq!(main_rows(&store).await, 3);
    let before = answers(&store).await;

    move_out(&store, &ledger, dir.path(), INCIDENTS)
        .await
        .unwrap();
    assert_eq!(answers(&store).await, before);
    let recovered = store
        .recover_runtime_incident("gone", 1, T + 10, "again")
        .await;
    assert_eq!(recovered.unwrap(), 1);

    // A later start of this release finds them, one without a Home refuses.
    let next = main_store(dir.path()).await;
    start(&next, None).await;
    assert!(next.runtime_incidents(1).await.is_err());
    assert!(next.upsert_runtime_incident(&open).await.is_err());
    // Before the Home is open they can be read, and a new one is lost at once.
    next.locate_incidents(Some(home.clone())).await.unwrap();
    assert_eq!(answers(&next).await, answers(&store).await);
    assert!(next.upsert_runtime_incident(&open).await.is_err());
    next.note_runtime_incident(&open).await.unwrap();
    assert_eq!(next.incident_writes_lost(), 1);
    start(&next, Some((&home, &ledger))).await;
    assert_eq!(answers(&next).await, answers(&store).await);
    assert_eq!(one(&next, "c").await.state, "recovered");

    // Whoever asks for the way back gets the newest state, and new rows.
    let late = incident("d", T + 11, Some("gone"), json!({"text": "after the move"}));
    next.upsert_runtime_incident(&late).await.unwrap();
    let before = answers(&next).await;
    assert_eq!(main_rows(&next).await, 3);
    next.return_incidents(&ledger).await.unwrap();
    assert_eq!(answers(&next).await, before);
    assert_eq!(main_rows(&next).await, 4);
    let last = main_store(dir.path()).await;
    start(&last, Some((&home, &ledger))).await;
    assert_eq!(answers(&last).await, before);
    move_out(&last, &ledger, dir.path(), INCIDENTS)
        .await
        .unwrap();
    assert_eq!(answers(&last).await, before);
}

/// A store whose incidents are in the ledger, and a way to break that.
async fn moved(dir: &Path) -> (Store, rusqlite::Connection) {
    let store = main_store(dir).await;
    let ledger = ledger(dir);
    move_out(&store, &ledger, dir, INCIDENTS).await.unwrap();
    let db = rusqlite::Connection::open(dir.join("home/home.sqlite3")).unwrap();
    (store, db)
}

#[tokio::test]
async fn a_failing_ledger_costs_only_the_incident() {
    let dir = tempfile::tempdir().unwrap();
    let (store, db) = moved(dir.path()).await;
    let first = incident("first", T, Some("gone"), json!({}));
    store.note_runtime_incident(&first).await.unwrap();
    assert_eq!(store.incident_writes_lost(), 0);

    db.execute_batch(
        "CREATE TRIGGER no_insert BEFORE INSERT ON core_signal_incidents
            BEGIN SELECT RAISE(ABORT,'broken'); END;
         CREATE TRIGGER no_update BEFORE UPDATE ON core_signal_incidents
            BEGIN SELECT RAISE(ABORT,'broken'); END;",
    )
    .unwrap();
    let second = incident("second", T, Some("gone"), json!({}));
    store.note_runtime_incident(&second).await.unwrap();
    let recovered = store.note_incident_recovery("gone", 1, T + 1, "back").await;
    assert_eq!(recovered.unwrap(), 0);
    assert_eq!(store.incident_writes_lost(), 2);
    // Who needs the row is told.
    assert!(store.upsert_runtime_incident(&second).await.is_err());

    db.execute_batch("DROP TRIGGER no_insert; DROP TRIGGER no_update;")
        .unwrap();
    // Later, when a write has its full time again.
    *store.incidents.last_loss.lock().unwrap() = None;
    store.note_runtime_incident(&second).await.unwrap();
    let recovered = store.note_incident_recovery("gone", 1, T + 1, "back").await;
    assert_eq!(recovered.unwrap(), 2);
    assert_eq!(store.incident_writes_lost(), 2);
}

#[tokio::test]
async fn a_ledger_that_hangs_holds_up_nobody_for_long() {
    let dir = tempfile::tempdir().unwrap();
    let (store, db) = moved(dir.path()).await;
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let since = std::time::Instant::now();
    for id in 0..5 {
        let write = incident(&id.to_string(), T, None, json!({}));
        store.note_runtime_incident(&write).await.unwrap();
    }
    assert!(since.elapsed() < std::time::Duration::from_secs(4));
    assert_eq!(store.incident_writes_lost(), 5);
    db.execute_batch("ROLLBACK").unwrap();
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_runtime_incident_contract() {
    let (_, url) = std::env::vars()
        .find(|(key, _)| key.ends_with("_TEST_POSTGRES_URL"))
        .expect("the PostgreSQL gate names an isolated empty database");
    contract(&url).await;
}
