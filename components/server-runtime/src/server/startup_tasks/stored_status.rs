//! A restart shows a session whose worker is gone as Exited, whatever its row
//! says. The row gets that status too, but only once the session's Machine had
//! the time to report its workers: until then the row may still be right, and
//! others read it to learn whether a session could have a live worker.
use super::{Hub, Store};

/// The sessions whose row said Starting or Running, read once.
#[derive(Default)]
pub(super) struct StoredStatuses(Option<Vec<String>>);

impl StoredStatuses {
    /// Store what is settled. Returns whether a Machine, or room in the
    /// queue to the store, is still waited for.
    pub(super) async fn settle(
        &mut self,
        hub: &Hub,
        store: Option<&Store>,
        settled: impl Fn(&str) -> bool,
    ) -> bool {
        let Some(store) = store else {
            return false;
        };
        let sessions = match self.0.take() {
            Some(sessions) => sessions,
            None => match store.sessions_stored_as_started().await {
                Ok(sessions) => sessions,
                Err(error) => {
                    tracing::warn!(%error, "the stored statuses stay until the next restart");
                    vec![]
                }
            },
        };
        let waits = |id: &String| {
            let machine = hub.session_info(id).map(|info| info.meta.machine_id);
            machine.is_some_and(|machine| !settled(&machine)) || !hub.store_exited(id)
        };
        let left: Vec<String> = sessions.into_iter().filter(waits).collect();
        let waiting = !left.is_empty();
        self.0 = Some(left);
        waiting
    }
}

#[cfg(test)]
mod tests {
    use super::super::restore_hub_from_store;
    use super::StoredStatuses;
    use crate::agent_model::Status;
    use crate::core::{Hub, PersistenceHealth, QueuedMessage, StoreSink, StoreWrite};
    use crate::prompt_origin::DeliveryOrigin;
    use std::sync::Arc;

    #[tokio::test]
    async fn a_status_that_a_restart_corrects_is_stored_and_nothing_starts() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let store = fixture.state.store.as_ref().unwrap();
        for (id, status) in [
            ("starts", Status::Starting),
            ("runs", Status::Running),
            ("lives", Status::Running),
            ("crashed", Status::Crashed),
        ] {
            let mut meta = crate::store::fixtures::session(id);
            meta.status = status;
            store.insert_session(&meta).await.unwrap();
            let waits = QueuedMessage {
                id: format!("row-{id}"),
                text: "go on".into(),
                content: vec![],
                cmid: Some(format!("wake-{id}")),
                schedule: None,
                origin: Some(DeliveryOrigin::controller("schedule".into())),
                initiator: None,
                explicit: None,
            };
            store.update_pending(id, &[waits], &[]).await.unwrap();
        }
        let health = Arc::new(PersistenceHealth::default());
        let (sink, mut writes) = StoreSink::channel(4096, health);
        let hub = Hub::with_store(Some(sink));
        restore_hub_from_store(store, &hub).await.unwrap();
        // The worker of this one reports before the time is over.
        hub.set_status("lives", Status::Running, None);
        let (tx, mut sent) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        while writes.try_recv().is_ok() {}
        let mut stored = || {
            std::iter::from_fn(|| writes.try_recv().ok())
                .map(|write| match write {
                    StoreWrite::UpdateStatus { session_id, status } => (session_id, status),
                    _ => panic!("only the status is stored"),
                })
                .collect::<Vec<_>>()
        };

        let mut statuses = StoredStatuses::default();
        assert!(statuses.settle(&hub, Some(store), |_| false).await);
        assert_eq!(stored(), [], "a worker may still report");
        assert!(!statuses.settle(&hub, Some(store), |_| true).await);
        let corrected = stored();
        let exited = |id: &str| (id.to_owned(), Status::Exited);
        assert_eq!(corrected, [exited("runs"), exited("starts")]);
        assert!(!statuses.settle(&hub, Some(store), |_| true).await);
        assert_eq!(stored(), [], "once");
        assert!(sent.try_recv().is_err(), "nothing leaves the queue");
        for (id, status) in corrected {
            assert_eq!(hub.session_info(&id).unwrap().queue_count, 1);
            store.update_status(&id, status).await.unwrap();
        }
        assert_eq!(store.sessions_stored_as_started().await.unwrap(), ["lives"]);
    }

    /// Each waits for room, and is looked at again before it is stored.
    #[tokio::test]
    async fn a_corrected_status_waits_while_the_queue_to_the_store_is_full() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let store = fixture.state.store.as_ref().unwrap();
        for id in ["returns", "runs", "starts"] {
            let mut meta = crate::store::fixtures::session(id);
            meta.status = Status::Running;
            store.insert_session(&meta).await.unwrap();
        }
        let (sink, mut writes) = StoreSink::channel(64, Arc::new(PersistenceHealth::default()));
        let hub = Hub::with_store(Some(sink.clone()));
        restore_hub_from_store(store, &hub).await.unwrap();
        while sink.send(StoreWrite::UpdateStatus {
            session_id: "other".into(),
            status: Status::Running,
        }) {}

        let mut statuses = StoredStatuses::default();
        assert!(statuses.settle(&hub, Some(store), |_| true).await);
        assert!(statuses.settle(&hub, Some(store), |_| true).await);
        // The worker of this one comes back meanwhile.
        hub.set_status("returns", Status::Running, None);
        while writes.try_recv().is_ok() {}
        assert!(!statuses.settle(&hub, Some(store), |_| true).await);
        let mut stored = Vec::new();
        while let Ok(write) = writes.try_recv() {
            match write {
                StoreWrite::UpdateStatus { session_id, status } => {
                    stored.push((session_id, status))
                }
                _ => panic!("only the status is stored"),
            }
        }
        let exited = |id: &str| (id.to_owned(), Status::Exited);
        assert_eq!(stored, [exited("runs"), exited("starts")]);
        assert!(!statuses.settle(&hub, Some(store), |_| true).await);
        assert!(writes.try_recv().is_err(), "once");
    }
}
