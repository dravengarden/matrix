use super::*;
use crate::store::Store;

async fn storage() -> (tempfile::TempDir, SqliteStorage) {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("main.sqlite3").display());
    let storage = SqliteStorage::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    storage.migrate().await.unwrap();
    seed(&storage).await;
    (dir, storage)
}

/// Sessions that differ in each part of the index, one of them without events.
async fn seed(storage: &SqliteStorage) {
    let events = [
        (
            "talked",
            serde_json::json!({"kind":"update","update":{"sessionUpdate":"user_message_chunk"}}),
        ),
        (
            "ended",
            serde_json::json!({"kind":"turn_end","stop_reason":"end_turn"}),
        ),
        (
            "crashed",
            serde_json::json!({"kind":"lifecycle","status":"crashed","detail":"Provider authentication required - sign in"}),
        ),
        ("odd", serde_json::json!({"note":"no kind"})),
    ];
    storage
        .insert_session(&crate::store::fixtures::session("silent"))
        .await
        .unwrap();
    for (at, (id, payload)) in events.into_iter().enumerate() {
        storage
            .insert_session(&crate::store::fixtures::session(id))
            .await
            .unwrap();
        for seq in [3, 4] {
            sql::query(
                "INSERT INTO events(session_id, seq, ts_ms, payload) VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(id)
            .bind(seq)
            .bind(i64::try_from(at).unwrap() * 100 + seq)
            .bind(&payload)
            .execute(&storage.pool)
            .await
            .unwrap();
        }
    }
}

fn describe(index: &[RestoreIndexRow]) -> Vec<String> {
    index
        .iter()
        .map(|row| {
            format!(
                "{} {} {:?} {:?} {:?} {:?} {} {}",
                row.meta.id,
                row.event_count,
                row.first_event_seq,
                row.last_event_seq,
                row.last_event_at_ms,
                row.context_marker,
                row.turn_control_evidence,
                row.awaiting_provider_recovery,
            )
        })
        .collect()
}

#[tokio::test]
async fn both_reads_give_the_same_index() {
    let (_dir, storage) = storage().await;
    let sequence = describe(&storage.load_restore_index().await.unwrap());
    let beside = storage
        .load_restore_index_beside(async |_| Ok(()))
        .await
        .unwrap()
        .expect("nothing wrote");
    assert_eq!(describe(&beside), sequence);
    let row = |id: &str| {
        beside
            .iter()
            .find(|row| row.meta.id == id)
            .unwrap_or_else(|| panic!("{id}"))
    };
    assert_eq!(beside.len(), 5);
    assert_eq!(row("silent").event_count, 0);
    assert_eq!(row("silent").last_event_at_ms, None);
    assert_eq!(row("ended").last_event_at_ms, Some(104));
    assert_eq!(
        (row("ended").first_event_seq, row("ended").last_event_seq),
        (Some(3), Some(4))
    );
    assert_eq!(
        row("talked").context_marker.as_deref(),
        Some("user_message_chunk")
    );
    assert!(row("crashed").awaiting_provider_recovery);
    assert!(row("odd").turn_control_evidence);
    assert!(!row("ended").turn_control_evidence);
}

#[tokio::test]
async fn a_commit_during_the_reads_discards_them() {
    let (_dir, storage) = storage().await;
    let write = async |_| {
        sql::query("UPDATE sessions SET title='moved' WHERE id='ended'")
            .execute(&storage.pool)
            .await?;
        Ok(())
    };
    assert!(
        storage
            .load_restore_index_beside(write)
            .await
            .unwrap()
            .is_none()
    );
    // A connection that opened before the commit and one that opens after it.
    for _ in 0..2 {
        assert!(
            storage
                .load_restore_index_beside(async |_| Ok(()))
                .await
                .unwrap()
                .is_some()
        );
    }
}

#[tokio::test]
async fn a_writer_finds_a_connection_during_the_reads() {
    let (_dir, storage) = storage().await;
    let free = async |_own| {
        let mut held = Vec::new();
        for _ in 0..storage.pool.options().get_max_connections() - CONNECTIONS {
            held.push(sql::acquire(&storage.pool).await?);
        }
        assert!(!held.is_empty());
        Ok(())
    };
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        storage.load_restore_index_beside(free),
    );
    // Opening a connection commits, so this read itself may be discarded.
    read.await.expect("no wait").unwrap();
}

#[tokio::test]
async fn any_failed_read_fails_the_index() {
    let (_dir, storage) = storage().await;
    let beside = storage
        .load_restore_index_beside(async |_| anyhow::bail!("pending_policy_intent"))
        .await;
    assert_eq!(beside.err().unwrap().to_string(), "pending_policy_intent");
    // Each statement names an index it cannot do without. One connection
    // changes them all, so that none works from an outdated schema.
    let mut schema = sql::acquire(&storage.pool).await.unwrap();
    for index in [
        "events_seq_idx",
        "events_session_activity_idx",
        "events_session_context_marker_v2_idx",
        "events_session_turn_control_idx",
        "events_session_auth_recovery_idx",
    ] {
        let definition: String = sql::query_scalar("SELECT sql FROM sqlite_schema WHERE name = ?1")
            .bind(index)
            .fetch_one(&mut *schema)
            .await
            .unwrap();
        sql::query(&format!("DROP INDEX {index}"))
            .execute(&mut *schema)
            .await
            .unwrap();
        assert!(
            storage
                .load_restore_index_beside(async |_| Ok(()))
                .await
                .is_err(),
            "{index}"
        );
        assert!(storage.load_restore_index().await.is_err(), "{index}");
        sql::query(&definition).execute(&mut *schema).await.unwrap();
        assert!(storage.load_restore_index().await.is_ok(), "{index}");
    }
}

/// The policy check runs beside the index, and still decides alone.
#[tokio::test]
async fn a_pending_policy_refuses_startup_in_both_reads() {
    for file in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let url = if file {
            format!("sqlite://{}", dir.path().join("main.sqlite3").display())
        } else {
            "sqlite::memory:".to_owned()
        };
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .insert_session(&crate::store::fixtures::session("held"))
            .await
            .unwrap();
        let pins = std::collections::HashSet::new();
        assert_eq!(store.load_startup_sessions(&pins).await.unwrap().len(), 1);
        store
            .execute_for_test("UPDATE sessions SET required_policy_schema=1")
            .await
            .unwrap();
        let single = store.frozen_policy("held").await.unwrap_err().to_string();
        let startup = store.load_startup_sessions(&pins).await.err().unwrap();
        assert_eq!(startup.to_string(), single);
    }
}

/// Steady commits discard the first read. The second one is a snapshot whose
/// answer counts in any case, so startup never reads a third time.
#[tokio::test]
async fn steady_commits_cost_startup_one_more_read_at_most() {
    let (dir, storage) = storage().await;
    let url = format!("sqlite://{}", dir.path().join("main.sqlite3").display());
    let store = Store::connect(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    let writer = tokio::spawn(async move {
        loop {
            sql::query("UPDATE sessions SET title=hex(randomblob(4)) WHERE id='ended'")
                .execute(&storage.pool)
                .await
                .unwrap();
        }
    });
    let pins = std::collections::HashSet::new();
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        store.load_startup_sessions(&pins),
    )
    .await;
    writer.abort();
    assert_eq!(read.expect("no loop").unwrap().len(), 5);
}
