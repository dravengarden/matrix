use super::*;
use crate::core::{
    Event, HISTORY_MAX_BYTES, HISTORY_PAGE, Hub, runtime_reconciliation_tests::restored_busy,
};
use crate::persistence::EventReducer;
use crate::store::fixtures::{TranscriptHome, session};
use crate::transcript::import::{Pace, Returning};
use crate::transcript::writer::Change;
use serde_json::json;
use std::collections::HashMap;

const ID: &str = "view";

async fn world() -> (tempfile::TempDir, Store, TranscriptHome) {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("main.db").display());
    let store = Store::connect(&url, dir.path().join("images"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store.insert_session(&session(ID)).await.unwrap();
    let home = TranscriptHome::new(&store).await;
    (dir, store, home)
}

fn row(seq: u64) -> Envelope {
    Envelope {
        session_id: ID.into(),
        seq,
        cmid: None,
        event: Event::TurnEnd {
            stop_reason: format!("end-{seq}"),
            usage: None,
        },
    }
}

fn text(seq: u64, value: &str) -> Envelope {
    Envelope {
        event: Event::Update {
            update: json!({"sessionUpdate":"agent_message_chunk","messageId":"one",
                "content":{"type":"text","text":value}}),
        },
        ..row(seq)
    }
}

fn hub(rows: Vec<Envelope>) -> Hub {
    let mut restored = restored_busy(ID);
    restored.meta.status = Status::Exited;
    restored.next_seq = rows.last().map_or(0, |e| e.seq + 1);
    restored.event_count = rows.len() as u64;
    restored.log = rows;
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![restored]);
    hub
}

async fn compare(view: &mut TranscriptView, hub: &Hub) {
    let snapshot = view.snapshot(Status::Exited).await.unwrap();
    assert_eq!(json!(snapshot), json!(hub.snapshot(ID).unwrap()));
    for (after, before) in [(None, None), (Some(69), Some(95)), (None, Some(40))] {
        let window = view
            .log_window(Status::Exited, after, before, 17)
            .await
            .unwrap();
        assert_eq!(
            json!(window),
            json!(hub.log_window(ID, after, before, 17, |_| true).unwrap())
        );
    }
    let mut before = u64::MAX;
    loop {
        let page = view.history_page(before, HISTORY_PAGE).await.unwrap();
        assert_eq!(json!(page), json!(hub.history_page(ID, before).unwrap()));
        let Some(next) = page.1 else {
            assert!(page.2);
            break;
        };
        assert!(next < before);
        before = next;
    }
}

#[tokio::test]
async fn transcript_view_matches_hub_across_move_partial_commit_restart_and_return() {
    let (_dir, store, home) = world().await;
    let rows = (0..270).map(row).collect::<Vec<_>>();
    store
        .upsert_event_batch(&rows[..75], &HashMap::from([(ID.to_owned(), 75)]))
        .await
        .unwrap();
    assert!(TranscriptView::open(store.clone(), ID).await.is_err());
    home.take(&store, ID, &[]).await;
    let expected = hub(rows.clone());
    let mut view = TranscriptView::open(store.clone(), ID).await.unwrap();
    for e in &rows[75..] {
        view.observe(e.seq, Some(e.clone())).unwrap();
    }
    compare(&mut view, &expected).await;
    home.append(ID, rows[75..111].to_vec()).await;
    compare(&mut view, &expected).await;
    assert_eq!(view.pending.len(), 159);
    view.evict();
    compare(&mut view, &expected).await;
    // A crash loses the volatile suffix. Replay from the ledger position,
    // even though the older main Store still stops at 75.
    drop(view);
    let mut replay = TranscriptView::open(store.clone(), ID).await.unwrap();
    compare(&mut replay, &hub(rows[..111].to_vec())).await;
    assert!(replay.observe(110, Some(row(110))).is_err());
    for e in &rows[111..] {
        replay.observe(e.seq, Some(e.clone())).unwrap();
    }
    compare(&mut replay, &expected).await;
    home.append(ID, rows[111..].to_vec()).await;
    // Lost commit response, before the owner can retire the live rows.
    drop(replay);
    let mut reopened = TranscriptView::open(store.clone(), ID).await.unwrap();
    compare(&mut reopened, &expected).await;
    assert!(reopened.pending.is_empty());
    while let Some(new) = store.new_rows(ID).await.unwrap() {
        store
            .settle_new_rows(ID, &new, &[], 1, false)
            .await
            .unwrap();
    }
    let mut back = Returning::begin(&Pace::default(), &store, &home.ledger, ID)
        .await
        .unwrap()
        .unwrap();
    assert!(back.catch_up(None).await.unwrap());
    compare(&mut reopened, &expected).await;
    back.settle().await.unwrap();
    assert!(reopened.snapshot(Status::Exited).await.is_err());
    assert!(TranscriptView::open(store.clone(), ID).await.is_err());
    assert_eq!(
        json!(store.history_page(ID, 120, HISTORY_PAGE).await.unwrap()),
        json!(expected.history_page(ID, 120).unwrap())
    );
}

#[tokio::test]
async fn transcript_view_live_revision_survives_earlier_checkpoint_and_sparse_keys() {
    let (_dir, store, home) = world().await;
    home.take(&store, ID, &[]).await;
    let mut view = TranscriptView::open(store.clone(), ID).await.unwrap();
    let mut reducer = EventReducer::default();
    let first = text(0, "a");
    let second = text(1, "b");
    let last = text(2, "c");
    for e in [&first, &second, &last] {
        view.observe(e.seq, reducer.reduce(e.clone())).unwrap();
    }
    view.observe(3, Some(row(3))).unwrap();
    let expected = hub(vec![text(0, "abc"), row(3)]);
    compare(&mut view, &expected).await;
    home.append(ID, vec![first, second]).await;
    compare(&mut view, &expected).await;
    assert!(view.event(1).await.unwrap().is_none());
    assert_eq!(json!(view.event(0).await.unwrap()), json!(text(0, "abc")));
    home.append(ID, vec![last, row(3)]).await;
    view.refresh().await.unwrap();
    assert_eq!((view.pending.len(), view.bytes), (0, 0));
    compare(&mut view, &expected).await;
    let mut reopened = TranscriptView::open(store.clone(), ID).await.unwrap();
    compare(&mut reopened, &expected).await;
    assert!(home.change(ID, Change::Clear { from: 4 }).await);
    assert!(reopened.event(0).await.is_err());
    assert!(reopened.snapshot(Status::Busy).await.is_err());
    let mut cleared = TranscriptView::open(store, ID).await.unwrap();
    assert!(cleared.snapshot(Status::Busy).await.unwrap().0.is_empty());
    assert!(cleared.observe(4, Some(row(0))).is_err());
}

#[tokio::test]
async fn transcript_view_caps_and_refusals_do_not_advance_or_drop_output() {
    let (_dir, store, home) = world().await;
    home.take(&store, ID, &[]).await;
    let mut view = TranscriptView::open(store, ID).await.unwrap();
    assert!(view.observe(1, Some(row(1))).is_err());
    let mut foreign = row(0);
    foreign.session_id = "other".into();
    assert!(view.observe(0, Some(foreign)).is_err());
    assert!(
        view.observe(0, Some(text(0, &"a".repeat(MAX_PENDING_BYTES))))
            .is_err()
    );
    for seq in 0..1024 {
        view.observe(seq, Some(row(seq))).unwrap();
    }
    assert!(view.observe(1024, Some(row(1024))).is_err());
    assert_eq!(view.next, 1024);
    assert!(view.history_page(10, 0).await.is_err());
    assert!(view.history_page(10, usize::MAX).await.is_err());
    let (window, start) = view
        .log_window(Status::Busy, None, None, usize::MAX)
        .await
        .unwrap();
    assert_eq!(window.len(), HOT_TAIL);
    assert!(!start);
    view.evict();
    assert_eq!(view.event(0).await.unwrap().unwrap().seq, 0);
    assert!(view.history_page(1, 1).await.unwrap().2);
}

#[tokio::test]
async fn transcript_view_large_object_page_always_advances() {
    let (_dir, store, home) = world().await;
    home.take(&store, ID, &[]).await;
    let big = text(1, &"z".repeat(HISTORY_MAX_BYTES + 1));
    home.append(ID, vec![row(0), big.clone(), row(2)]).await;
    let mut view = TranscriptView::open(store, ID).await.unwrap();
    for before in [3, 2, 1] {
        let (page, next, start) = view.history_page(before, HISTORY_PAGE).await.unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].seq, before - 1);
        assert_eq!(next, (before > 1).then_some(before - 1));
        assert_eq!(start, before == 1);
    }
    assert_eq!(json!(view.event(1).await.unwrap()), json!(big));
}

#[tokio::test]
async fn transcript_view_reopens_on_the_decided_side_after_each_handover_cut() {
    use crate::store::fixtures::SqliteWriteLatch;

    for (cut, returning, moved) in [
        ("transcript::marked", false, false),
        ("transcript::sealed", false, true),
        ("transcript::returning", true, true),
        ("transcript::returned", true, false),
    ] {
        let (dir, store, home) = world().await;
        store
            .upsert_event_batch(&[row(0)], &HashMap::from([(ID.to_owned(), 1)]))
            .await
            .unwrap();
        if returning {
            home.take(&store, ID, &[]).await;
        }
        let latch = SqliteWriteLatch::new(cut);
        // Drop the operation at the writer's real checkpoint without a sleep
        // or a detached task. The next reader gets fresh database connections.
        {
            let change = async {
                if returning {
                    let mut back = Returning::begin(&Pace::default(), &store, &home.ledger, ID)
                        .await
                        .unwrap()
                        .unwrap();
                    assert!(back.catch_up(None).await.unwrap());
                    back.settle().await.unwrap();
                } else {
                    home.take(&store, ID, &[]).await;
                }
            };
            tokio::select! {
                () = latch.scope(change) => panic!("missed checkpoint {cut}"),
                () = latch.reached() => {}
            }
        }
        let url = format!("sqlite://{}", dir.path().join("main.db").display());
        let recovered = Store::connect(&url, dir.path().join("images"))
            .await
            .unwrap();
        home.serve(&recovered).await;
        recovered.settle_transcript_marks().await.unwrap();
        let view = TranscriptView::open(recovered.clone(), ID).await;
        assert_eq!(view.is_ok(), moved, "{cut}");
        if let Ok(mut view) = view {
            compare(&mut view, &hub(vec![row(0)])).await;
        }
        let (page, _, start) = recovered.history_page(ID, 1, HISTORY_PAGE).await.unwrap();
        assert!(start);
        assert_eq!(json!(page), json!([row(0)]), "{cut}");
    }
}

#[tokio::test]
async fn transcript_view_older_main_without_mark_cannot_mask_ledger_rows() {
    let (dir, store, home) = world().await;
    store
        .upsert_event_batch(&[row(0)], &HashMap::from([(ID.to_owned(), 1)]))
        .await
        .unwrap();
    let old = dir.path().join("older.db");
    rusqlite::Connection::open(dir.path().join("main.db"))
        .unwrap()
        .execute("VACUUM INTO ?1", [old.to_str().unwrap()])
        .unwrap();
    home.take(&store, ID, &[]).await;
    home.append(ID, vec![row(1), row(2)]).await;

    let older = Store::connect_read_only(&format!("sqlite://{}", old.display()), home.path())
        .await
        .unwrap();
    older.locate_transcripts(home.path()).await.unwrap();
    let mut view = TranscriptView::open(older, ID).await.unwrap();
    compare(&mut view, &hub(vec![row(0), row(1), row(2)])).await;
}
