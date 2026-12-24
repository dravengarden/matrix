//! Brings back the sessions whose history could not be read.

use std::time::Duration;

use tokio::sync::watch;

use super::super::moved_rows::{self, Seen};
use super::{Hub, Store};

/// Between two attempts.
const RETRY: Duration = Duration::from_secs(10);
/// Between two sessions that both have prompts waiting, as between the first
/// starts of a Provider account's sessions after an outage.
const GAP: Duration = Duration::from_secs(15);

/// Try the held sessions again and again, and let them go on one by one.
pub fn spawn_history_recovery(hub: &Hub, store: Option<&Store>, shutdown: &watch::Receiver<bool>) {
    let (hub, store, mut shutdown) = (hub.clone(), store.cloned(), shutdown.clone());
    tokio::spawn(async move {
        tokio::select! {
            () = recover(&hub, store.as_ref(), RETRY, GAP) => {}
            _ = shutdown.wait_for(|stop| *stop) => {}
        }
    });
}

/// Read the history again, and first bring the main Store up to its end.
async fn read_again(hub: &Hub, store: Option<&Store>, id: &str) -> anyhow::Result<()> {
    if !hub.session_is_cold(id) {
        // Its output was paused. The history was here all the time.
        return Ok(());
    }
    if let Some(store) = store
        && store.transcript_moved(id).await?
    {
        moved_rows::apply(store, id, Seen::AtStart).await?;
    }
    hub.ensure_resident(id, "history_recovery").await?;
    Ok(())
}

async fn recover(hub: &Hub, store: Option<&Store>, retry: Duration, gap: Duration) {
    // The rows settle notices, which may be on their way to the Home.
    if let Some(store) = store {
        store.notices_ready().await;
    }
    loop {
        tokio::time::sleep(retry).await;
        for id in hub.paused_cold_sessions() {
            if let Err(error) = read_again(hub, store, &id).await {
                tracing::debug!(session = %id, error = %format!("{error:#}"), "the history of a paused session is still unavailable");
            }
        }
        for id in hub.sessions_held_for_history() {
            if let Err(error) = read_again(hub, store, &id).await {
                tracing::debug!(session = %id, error = %format!("{error:#}"), "session history still unavailable");
                continue;
            }
            if !hub.forget_pause(&id).await {
                continue;
            }
            if hub.release_history(&id) == Some(true) {
                tokio::time::sleep(gap).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{DispatchReq, Status};

    #[tokio::test]
    async fn held_sessions_keep_their_queue_and_come_back_one_by_one() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!(
            "sqlite://{}?mode=rwc",
            dir.path().join("m.sqlite3").display()
        );
        let open = async || {
            let store = Store::connect(&url, dir.path().join("artifacts")).await;
            store.unwrap()
        };
        let before = open().await;
        before.migrate().await.unwrap();
        let home = crate::store::fixtures::TranscriptHome::new(&before).await;
        let ids = ["one", "two"];
        for id in ids {
            let mut meta = crate::store::fixtures::session(id);
            meta.status = Status::Running;
            before.insert_session(&meta).await.unwrap();
            let row = serde_json::json!({"id": format!("q-{id}"), "text": id});
            let queue = [serde_json::from_value(row).unwrap()];
            before.update_pending(id, &queue, &[]).await.unwrap();
            home.take(&before, id, &[]).await;
        }
        drop(before);
        // This one does not find the ledger at first.
        let store = open().await;
        let hub = Hub::new();
        super::super::restore_hub_from_store(&store, &hub)
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<DispatchReq>(8);
        hub.set_dispatch_tx(tx);
        assert_eq!(hub.sessions_held_for_history().len(), 2);
        for id in ids {
            let meta = hub.session_info(id).unwrap().meta;
            assert_eq!(
                meta.history_unavailable.as_deref(),
                Some(crate::core::HISTORY_UNAVAILABLE)
            );
            hub.retry_resource_wait(id);
        }

        let (retry, gap) = (Duration::from_millis(20), Duration::from_millis(500));
        let recovery = recover(&hub, Some(&store), retry, gap);
        let look = async {
            tokio::time::sleep(retry * 5).await;
            assert!(rx.try_recv().is_err(), "nothing is sent while held");
            assert_eq!(hub.sessions_held_for_history().len(), 2);
            store.locate_transcripts(home.path()).await.unwrap();
            // Their workers report while the sessions are still held.
            for id in ids {
                hub.ensure_resident(id, "test").await.unwrap();
                hub.set_status(id, Status::Running, None);
            }
            let first = rx.recv().await.unwrap();
            let at = tokio::time::Instant::now();
            assert_eq!(hub.sessions_held_for_history().len(), 1);
            let second = rx.recv().await.unwrap();
            assert!(at.elapsed() >= gap - retry);
            assert_ne!(first.session_id, second.session_id);
            assert!(hub.sessions_held_for_history().is_empty());
        };
        tokio::time::timeout(Duration::from_secs(20), async {
            tokio::select! {
                () = recovery => {}
                () = look => {}
            }
        })
        .await
        .unwrap();
        assert!(rx.try_recv().is_err());
    }
}
