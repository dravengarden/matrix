//! Contract tests for widget Clear generation ordering and live-widget
//! artifact rooting (SQLite and PostgreSQL).
use super::super::Store;
use super::super::session_widgets::order::OrderedWidgetWrite;
use super::super::session_widgets::{PublishOutcome, UpdateOutcome, WidgetWrite, WriteExtras};
use super::{session, test_support};
use crate::store::observed_sql as sql;
use serde_json::{Value, json};

fn sample_document(version: i64) -> Value {
    json!({"schema":"cowboy.widget/1","title":format!("W {version}"),"root":{"type":"divider"}})
}

async fn now(store: &Store, id: &str) -> OrderedWidgetWrite {
    store
        .order_widget_write(&store.admit_widget_write(id).await.unwrap())
        .await
}

/// Writes admitted before a Clear never commit after it: a publish does not
/// recreate a widget, an update does not change one, and a decision is not
/// recorded.
async fn writes_admitted_before_clear_are_refused(store: &Store) {
    let id = "widget-clear-race";
    store.insert_session(&session(id)).await.unwrap();
    assert!(matches!(
        store
            .publish_session_widget(
                &now(store, id).await,
                "kept",
                &sample_document(1),
                1,
                WriteExtras::default()
            )
            .await
            .unwrap(),
        PublishOutcome::Committed(_)
    ));
    let admitted = store.admit_widget_write(id).await.unwrap();
    assert_eq!(admitted.generation(), 0);
    store.clear_events(id, 0).await.unwrap();
    assert_eq!(store.session_widget_generation(id).await.unwrap(), 1);
    let stale = store.order_widget_write(&admitted).await;
    assert_eq!(
        store
            .publish_session_widget(
                &stale,
                "fresh",
                &sample_document(1),
                10,
                WriteExtras::default()
            )
            .await
            .unwrap(),
        PublishOutcome::Cleared
    );
    assert_eq!(
        store
            .update_session_widget(
                &stale,
                "kept",
                1,
                WidgetWrite::Document(sample_document(2)),
                10,
                WriteExtras::default()
            )
            .await
            .unwrap(),
        UpdateOutcome::Cleared
    );
    let record = super::super::session_widgets::interactions::StoredInteraction {
        cmid: "cmid-stale".into(),
        revision: 1,
        node_id: "app".into(),
        group_key: "app".into(),
        signature: "sig".into(),
        labels: Vec::new(),
        message: "hello".into(),
        created_at_ms: 2,
    };
    assert!(
        store
            .record_widget_interaction(&stale, "kept", &record)
            .await
            .unwrap()
            .is_none()
    );
    drop(stale);
    assert!(store.session_widget(id, "fresh").await.unwrap().is_none());
    // A write admitted after the Clear goes into the new transcript.
    assert!(matches!(
        store
            .publish_session_widget(
                &now(store, id).await,
                "fresh",
                &sample_document(1),
                11,
                WriteExtras::default()
            )
            .await
            .unwrap(),
        PublishOutcome::Committed(_)
    ));
}

#[tokio::test]
async fn sqlite_writes_admitted_before_clear_are_refused() {
    writes_admitted_before_clear_are_refused(&test_support::sqlite().await.store).await;
}

/// A recorded send is deliverable only under an admission of the current
/// generation and while it was recorded in that generation: after a Clear a
/// retried send answers from its record and queues nothing into the new
/// transcript, and neither does startup recovery.
async fn recorded_sends_of_cleared_widgets_are_not_deliverable(store: &Store) {
    use super::super::session_widgets::interactions::StoredInteraction;
    let id = "widget-send-clear";
    store.insert_session(&session(id)).await.unwrap();
    let document = json!({"schema":"cowboy.widget/1","title":"T","root":{"type":"divider"}});
    assert!(matches!(
        store
            .publish_session_widget(
                &now(store, id).await,
                "w",
                &document,
                1,
                WriteExtras::default()
            )
            .await
            .unwrap(),
        PublishOutcome::Committed(_)
    ));
    let record = StoredInteraction {
        cmid: "cmid-send-1".into(),
        revision: 1,
        node_id: "app".into(),
        group_key: "app".into(),
        signature: "sig".into(),
        labels: Vec::new(),
        message: "hello".into(),
        created_at_ms: 2,
    };
    let admitted = store.admit_widget_write(id).await.unwrap();
    assert!(
        store
            .record_widget_interaction(&store.order_widget_write(&admitted).await, "w", &record)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        store
            .widget_prompt_deliverable(&now(store, id).await, "cmid-send-1")
            .await
            .unwrap()
    );
    let recovered = store.undelivered_widget_decisions(0).await.unwrap();
    assert!(
        recovered
            .iter()
            .any(|(admission, cmid, _)| cmid == "cmid-send-1" && admission.generation() == 0)
    );
    store.clear_events(id, 0).await.unwrap();
    assert!(
        store
            .widget_interaction(id, "cmid-send-1")
            .await
            .unwrap()
            .is_some(),
        "the record survives to answer retries"
    );
    // Neither a fresh admission nor the record's own (recovery) delivers it.
    assert!(
        !store
            .widget_prompt_deliverable(&now(store, id).await, "cmid-send-1")
            .await
            .unwrap()
    );
    assert!(
        !store
            .widget_prompt_deliverable(&store.order_widget_write(&admitted).await, "cmid-send-1")
            .await
            .unwrap()
    );
    assert!(
        !store
            .widget_prompt_deliverable(&now(store, id).await, "unknown")
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn sqlite_recorded_sends_of_cleared_widgets_are_not_deliverable() {
    recorded_sends_of_cleared_widgets_are_not_deliverable(&test_support::sqlite().await.store)
        .await;
}

/// Waits until `count` backends of this database wait on a lock.
async fn lock_waiters(pool: &sqlx::PgPool, count: i64) {
    for _ in 0..500 {
        let (waiting,): (i64,) = sql::query_as(
            "SELECT COUNT(*) FROM pg_stat_activity \
             WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if waiting >= count {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("{count} lock waiters never appeared");
}

/// A live widget's document is a collector root: an image (or HTML poster)
/// named only by its widget row, its notice lost or pruned, survives the
/// collector; one named only by a cleared widget is collected.
async fn live_widget_documents_root_their_artifacts(store: &Store) {
    let artifacts = store.artifacts();
    let old = std::time::SystemTime::now() - std::time::Duration::from_hours(48);
    let mut urls = Vec::new();
    for (session_id, bytes) in [
        ("widget-root-live", b"png-live"),
        ("widget-root-gone", b"png-gone"),
    ] {
        store.insert_session(&session(session_id)).await.unwrap();
        let url = artifacts.put_bytes(bytes, "image/png").unwrap();
        let name = url.strip_prefix("/api/artifacts/").unwrap().to_owned();
        std::fs::File::options()
            .write(true)
            .open(artifacts.path(&name).unwrap())
            .unwrap()
            .set_modified(old)
            .unwrap();
        let document = json!({"schema":"cowboy.widget/1","title":"T","root":{"type":"image",
            "src":{"kind":"artifact","url":url},"alt":"sample"}});
        assert!(matches!(
            store
                .publish_session_widget(
                    &now(store, session_id).await,
                    "w",
                    &document,
                    1,
                    WriteExtras::default()
                )
                .await
                .unwrap(),
            PublishOutcome::Committed(_)
        ));
        urls.push(name);
    }
    store.clear_events("widget-root-gone", 0).await.unwrap();
    store.purge_deleted(3).await.unwrap();
    assert!(
        artifacts.path(&urls[0]).is_some(),
        "a live widget's poster was collected"
    );
    assert!(
        artifacts.path(&urls[1]).is_none(),
        "a cleared widget's poster was kept"
    );
}

#[tokio::test]
async fn sqlite_live_widget_documents_root_their_artifacts() {
    live_widget_documents_root_their_artifacts(&test_support::sqlite().await.store).await;
}

/// A live widget whose document PostgreSQL's JSON types would refuse (an
/// escaped NUL in opaque app props is valid JSON) never stops the
/// collector: documents are parsed in Rust, so the sweep completes and
/// still roots the artifacts the widget names.
async fn a_widget_the_database_cannot_cast_never_stops_collection(store: &Store) {
    let artifacts = store.artifacts();
    let id = "widget-root-nul";
    store.insert_session(&session(id)).await.unwrap();
    let mut names = Vec::new();
    for bytes in [b"png-nul-kept".as_slice(), b"png-nul-loose".as_slice()] {
        let url = artifacts.put_bytes(bytes, "image/png").unwrap();
        let name = url.strip_prefix("/api/artifacts/").unwrap().to_owned();
        std::fs::File::options()
            .write(true)
            .open(artifacts.path(&name).unwrap())
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_hours(48))
            .unwrap();
        names.push((url, name));
    }
    let document = json!({"schema":"cowboy.widget/1","title":"T","root":{"type":"app","id":"a",
        "title":"A","fallback":"f","code":"export default () => null",
        "props":{"text":"before\u{0}after"},"images":{"i":{"kind":"artifact","url":names[0].0}}}});
    assert!(
        serde_json::to_string(&document)
            .unwrap()
            .contains("\\u0000")
    );
    assert!(matches!(
        store
            .publish_session_widget(
                &now(store, id).await,
                "w",
                &document,
                1,
                WriteExtras::default()
            )
            .await
            .unwrap(),
        PublishOutcome::Committed(_)
    ));
    store.purge_deleted(3).await.unwrap();
    assert!(
        artifacts.path(&names[0].1).is_some(),
        "the widget's image was collected"
    );
    assert!(
        artifacts.path(&names[1].1).is_none(),
        "the sweep stopped before pruning"
    );
}

#[tokio::test]
async fn sqlite_a_widget_the_database_cannot_cast_never_stops_collection() {
    a_widget_the_database_cannot_cast_never_stops_collection(&test_support::sqlite().await.store)
        .await;
}
