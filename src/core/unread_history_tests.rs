use std::collections::HashMap;

use super::super::session_residency::ColdRestoreProjection;
use super::super::{Hub, QueuedMessage, RestoredSession, Status, runtime_reconciliation_tests};
use super::HISTORY_UNAVAILABLE;
use crate::store::{RestoreHistory, RestoreTail, TranscriptUnavailable};

const S: &str = "s";

fn restored(unavailable: bool) -> Hub {
    let row = serde_json::json!({"id":"q","text":"waits","cmid":"c"});
    let session = RestoredSession {
        queue: vec![serde_json::from_value::<QueuedMessage>(row).unwrap()],
        log: Vec::new(),
        ..runtime_reconciliation_tests::restored_busy(S)
    };
    let mut session = session;
    session.meta.status = Status::Exited;
    let cold = ColdRestoreProjection {
        history_unavailable: unavailable,
        ..Default::default()
    };
    let hub = Hub::new();
    let colds = HashMap::from([(S.to_owned(), cold)]);
    hub.restore_reconciling_runtime_with_cold_tails(vec![session], &colds);
    hub
}

fn queued(hub: &Hub) -> usize {
    hub.inner.sessions.lock()[S].queue.len()
}

fn reason(hub: &Hub) -> Option<String> {
    hub.session_info(S).unwrap().meta.history_unavailable
}

#[tokio::test]
async fn a_held_session_shows_why_and_sends_nothing_until_it_is_released() {
    for at_start in [true, false] {
        let hub = restored(at_start);
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        let failed = hub.ensure_resident_with(S, "test", |_| async {
            Err(anyhow::anyhow!("damaged").context(TranscriptUnavailable))
        });
        assert!(failed.await.is_err());
        assert_eq!(reason(&hub).as_deref(), Some(HISTORY_UNAVAILABLE));
        assert_eq!(hub.sessions_held_for_history(), [S]);
        assert_eq!(hub.release_history(S), None, "it is not back");

        let history = RestoreHistory {
            event_count: 3,
            next_seq: 90,
            context_marker: Some("user_message_chunk".to_owned()),
            last_event_at_ms: Some(5),
            ..RestoreHistory::default()
        };
        let read = hub.ensure_resident_with(S, "test", |_| async {
            Ok(RestoreTail {
                events: Vec::new(),
                reached_start: false,
                history: Some(history),
            })
        });
        assert!(read.await.unwrap());
        // What the start did not know.
        {
            let sessions = hub.inner.sessions.lock();
            assert_eq!((sessions[S].event_count, sessions[S].next_seq), (3, 90));
            assert_eq!(sessions[S].restored_last_event_at_ms, Some(5));
        }
        // Readable again, but it still waits for its turn.
        hub.retry_resource_wait(S);
        assert!(rx.try_recv().is_err());
        assert!(hub.history_unavailable(S).is_some());
        assert_eq!(queued(&hub), 1);

        assert_eq!(hub.release_history(S), Some(true));
        assert_eq!(reason(&hub), None);
        assert!(hub.sessions_held_for_history().is_empty());
        // It revives no stopped worker by itself.
        assert!(rx.try_recv().is_err());
        hub.retry_resource_wait(S);
        assert_eq!(rx.try_recv().unwrap().text, "waits");
    }
}

/// Another failure than an unreadable history holds nothing.
#[tokio::test]
async fn a_passing_store_error_does_not_hold_the_session() {
    let hub = restored(false);
    let read = |_| async { Err(anyhow::anyhow!("busy")) };
    assert!(hub.ensure_resident_with(S, "test", read).await.is_err());
    assert_eq!(reason(&hub), None);
}
