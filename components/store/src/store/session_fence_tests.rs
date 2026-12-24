use std::collections::BTreeSet;

use super::*;
use crate::store::{StorageBackend, Store, fixtures::session};

const ROWS: &str = "UPDATE sessions SET queue='[{}]', title='new' WHERE id=";

async fn with_sessions() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"));
    let store = store.await.unwrap();
    store.migrate().await.unwrap();
    for id in ["moved", "stays"] {
        store.insert_session(&session(id)).await.unwrap();
    }
    (store, dir)
}

fn pool(store: &Store) -> &sqlx::SqlitePool {
    match &store.backend {
        StorageBackend::Sqlite(db) => &db.pool,
        StorageBackend::Postgres(_) => unreachable!(),
    }
}

/// Whether the fence refuses this statement. Another error does not count.
async fn refused(store: &Store, statement: &str) -> bool {
    match store.execute_for_test(statement).await {
        Ok(()) => false,
        Err(error) => is_fenced_session_error(&error),
    }
}

async fn names(store: &Store, query: &str) -> Vec<String> {
    sql::query_scalar(query)
        .fetch_all(pool(store))
        .await
        .unwrap()
}

#[tokio::test]
async fn only_what_the_owner_of_the_queue_decides_is_fenced() {
    let (store, _dir) = with_sessions().await;
    store.fence_session_for_test("moved").await.unwrap();
    let columns = names(&store, "SELECT name FROM pragma_table_info('sessions')").await;
    assert!(columns.len() > 30);
    for column in &columns {
        // Another value for every column, whatever it holds.
        for id in ["moved", "stays"] {
            let statement = format!(
                "UPDATE sessions SET {column} = CASE WHEN json_valid({column}) \
                 THEN json_array({column}) ELSE {column} || 'x' END WHERE id='{id}'"
            );
            let fenced = id == "moved" && COLUMNS.contains(&column.as_str());
            assert_eq!(refused(&store, &statement).await, fenced, "{statement}");
        }
        let same = format!("UPDATE sessions SET {column}={column} WHERE id='moved'");
        assert!(!refused(&store, &same).await, "{same}");
    }
    let on = "SELECT DISTINCT tbl_name FROM sqlite_schema \
              WHERE type='trigger' AND instr(sql, 'session_ledger:session:')";
    let on: BTreeSet<_> = names(&store, on).await.into_iter().collect();
    let fenced = TABLES.into_iter().chain(["sessions"]).map(str::to_owned);
    assert_eq!(on, fenced.collect());
}

#[tokio::test]
async fn nothing_new_waits_in_the_rows_that_a_session_left() {
    let (store, _dir) = with_sessions().await;
    let wakeup = |id: &str| {
        format!(
            "INSERT INTO scheduled_wakeups (session_id, fire_at_ms, prompt) VALUES ('{id}', 1, 'p')"
        )
    };
    let transfer = |id: &str| {
        format!(
            "INSERT INTO session_draft_transfers (transfer_id, session_id, record, answered_at_ms, \
             ended_at_ms) VALUES ('t-{id}', '{id}', '{{}}', 1, 2)"
        )
    };
    let statements = [wakeup("moved"), transfer("moved")];
    for statement in &statements {
        store.execute_for_test(statement).await.unwrap();
    }
    store.fence_session_for_test("moved").await.unwrap();
    for table in TABLES {
        let change = format!("UPDATE {table} SET session_id=session_id WHERE session_id='moved'");
        assert!(refused(&store, &change).await, "{change}");
        let end = format!("DELETE FROM {table} WHERE session_id='moved'");
        store.execute_for_test(&end).await.unwrap();
    }
    for statement in &statements {
        assert!(refused(&store, statement).await, "{statement}");
    }
    assert!(refused(&store, "DELETE FROM sessions WHERE id='moved'").await);
    for statement in [wakeup("stays"), transfer("stays")] {
        store.execute_for_test(&statement).await.unwrap();
    }
    let gone = "DELETE FROM sessions WHERE id='stays'";
    store.execute_for_test(gone).await.unwrap();
}

#[tokio::test]
async fn only_the_transaction_that_opens_a_fence_passes_it() {
    let (store, _dir) = with_sessions().await;
    store.fence_session_for_test("moved").await.unwrap();
    let changes = format!("{ROWS}'moved'");
    let mut tx = sql::begin(pool(&store)).await.unwrap();
    let mark = open(&mut tx, "moved").await.unwrap();
    sql::query(&changes).execute(&mut *tx).await.unwrap();
    close(&mut tx, "moved", &mark).await.unwrap();
    sql::commit(tx).await.unwrap();
    assert!(!refused(&store, &changes).await, "nothing changes any more");
    let again = changes.replace("new", "newer");
    assert!(refused(&store, &again).await);

    // Given up half-way: the fence stands and nothing changed.
    let mut tx = sql::begin(pool(&store)).await.unwrap();
    open(&mut tx, "moved").await.unwrap();
    sql::query(&again).execute(&mut *tx).await.unwrap();
    sql::rollback(tx).await.unwrap();
    assert!(refused(&store, &again).await);

    let mut tx = sql::begin(pool(&store)).await.unwrap();
    assert!(open(&mut tx, "stays").await.is_err(), "it has no fence");
    assert!(close(&mut tx, "moved", "{}").await.is_err(), "it has one");
}

/// Whatever the actor gets is closed to the Hub, or named here with its reason.
#[test]
fn everything_that_moves_is_fenced() {
    use crate::session_import::{COLUMNS as KNOWN, Column};
    use crate::store::session_export::{Rows, TABLES as FOUND};
    let still_the_hubs = [
        // The Hub shows it from what the worker says.
        "status",
        // Nobody changes it.
        "created_at_ms",
    ];
    let columns = KNOWN.iter().filter(|(_, is)| matches!(is, Column::Moves));
    let moves: BTreeSet<_> = columns.map(|(name, _)| *name).collect();
    let fenced: BTreeSet<_> = COLUMNS.into_iter().chain(still_the_hubs).collect();
    assert_eq!(moves, fenced);

    let tables = FOUND.iter().filter(|(_, _, is)| *is == Rows::Moves);
    let moves: BTreeSet<_> = tables.map(|(name, _, _)| *name).collect();
    // The Hub goes on writing the evidence of prompts. An open wakeup refuses
    // the move, and a new one must not come behind it.
    let mut closed = moves.clone();
    assert!(closed.remove("prompt_dispatches") && closed.insert("scheduled_wakeups"));
    assert_eq!(closed, BTreeSet::from(TABLES));
}
