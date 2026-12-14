use super::*;
use crate::task_notifications::{Category, Occurrence};

const OFFLINE_AFTER: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(super) struct Offline {
    since: Option<Instant>,
    alerted: bool,
}

pub(in crate::server) fn machine_offline(state: &AppState, target: &str) -> bool {
    state.hub.session_info(target).is_some_and(|info| {
        let unavailable = |machine: &str| {
            machine != "local" && state.machine_control.connection_age(machine).is_none()
        };
        unavailable(&info.meta.machine_id)
            || info
                .meta
                .execution_binding
                .as_ref()
                .and_then(|binding| binding.decode().ok())
                .is_some_and(|binding| unavailable(&binding.environment.machine_id))
    })
}

impl Offline {
    pub(super) async fn observe(
        &mut self,
        state: &AppState,
        record: &PeerWatch,
        now: Instant,
    ) -> bool {
        let offline = machine_offline(state, &record.target);
        if self.alert_due(offline, now) {
            self.alerted = owner_occurrence(
                state,
                record,
                Occurrence {
                    session_id: record.target.clone(),
                    dedupe_key: format!("peer-offline:{}:{}", record.target, record.prompt),
                    category: Category::Input,
                    destination: String::new(),
                    marker: String::new(),
                },
            )
            .await;
        }
        offline
    }
    fn alert_due(&mut self, offline: bool, now: Instant) -> bool {
        self.since = offline.then(|| self.since.unwrap_or(now));
        !self.alerted
            && self
                .since
                .is_some_and(|since| now.duration_since(since) >= OFFLINE_AFTER)
    }
}

pub(super) async fn request(state: &AppState, record: &PeerWatch, id: &str) -> bool {
    let seq = state.hub.snapshot(&record.target).and_then(|(rows, _)| {
        rows.iter().rev().find_map(|row| match &row.event {
            crate::core::Event::PermissionRequest { request_id, .. } if request_id == id => {
                Some(row.seq)
            }
            _ => None,
        })
    });
    let occurrence = seq.map_or_else(
        || Occurrence {
            session_id: record.target.clone(),
            dedupe_key: format!("peer-input:{}:{id}", record.target),
            category: Category::Input,
            destination: String::new(),
            marker: String::new(),
        },
        |seq| Occurrence::permission(&record.target, seq),
    );
    owner_occurrence(state, record, occurrence).await
}

/// A stalled executor still needs attention, but there is no reason to
/// start a cold planner turn simply to tell the owner about it.
pub(super) async fn idle(state: &AppState, record: &PeerWatch) -> bool {
    owner_occurrence(
        state,
        record,
        Occurrence {
            session_id: record.target.clone(),
            dedupe_key: format!("peer-idle:{}:{}", record.target, record.prompt),
            category: Category::Input,
            destination: String::new(),
            marker: String::new(),
        },
    )
    .await
}

async fn owner_occurrence(state: &AppState, record: &PeerWatch, occurrence: Occurrence) -> bool {
    if record.owner.is_none() || deliverable_title(&state.hub, record).is_none() {
        return false;
    }
    let Some(store) = &state.store else {
        return false;
    };
    if let Err(error) = store
        .record_occurrence(&occurrence, chrono::Utc::now().timestamp_millis())
        .await
    {
        tracing::warn!(target = %record.target, %error, "peer owner alert will retry");
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::OWNER_ID;

    #[tokio::test]
    async fn peer_idle_reminders_alert_owner_without_cold_waking_the_parent() {
        let mut fixture = super::super::tests::fixture().await;
        let (stop, writer) = super::super::tests::attach_store_hub(&mut fixture);
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        for (sender, status, idle, owner_only) in [
            ("dormant", Status::Exited, 1, true),
            ("idle", Status::Running, 6, true),
            ("warm", Status::Running, 1, false),
            ("busy", Status::Busy, 6, false),
        ] {
            let target = format!("{sender}-child");
            fixture.add(sender, "claude-code", false).await;
            fixture.add(&target, "codex", false).await;
            let mut loaded = store
                .load_all()
                .await
                .unwrap()
                .into_iter()
                .find(|row| row.meta.id == sender)
                .unwrap();
            loaded.last_event_at_ms = Some(chrono::Utc::now().timestamp_millis() - idle * 60_000);
            super::super::tests::restore_loaded(&state.hub, loaded);
            state.hub.set_status(sender, status, None);
            let watch = Watch::new(
                sender.into(),
                Some(OWNER_ID.into()),
                target.clone(),
                "brief".into(),
                false,
            );
            store.insert_peer_watch(&watch.record).await.unwrap();
            let mut reminders = Reminders {
                sent: 1,
                idle_sent: true,
                ..Reminders::default()
            };
            let mut saved = Vec::new();
            let before = state.hub.session_last_activity(sender).unwrap();
            assert_eq!(
                send_idle_advisory(state, &watch, &mut reminders, &mut saved, Vec::new())
                    .await
                    .unwrap(),
                Some(Reminder::Idle)
            );
            assert_eq!(saved.len(), 1);
            let queue = state.hub.queue_and_drafts(sender, |_| true).unwrap().0;
            let alerts = || async {
                store
                    .due_intents(chrono::Utc::now().timestamp_millis() + 60_000, 10)
                    .await
                    .unwrap()
                    .into_iter()
                    .filter(|intent| intent.session_id == target)
                    .collect::<Vec<_>>()
            };
            if owner_only {
                assert!(queue.is_empty(), "{sender} must stay asleep");
                assert!(reminders.outstanding.is_empty());
                assert_eq!(state.hub.session_last_activity(sender), Some(before));
                // Restart/retry may see the same condition, but the alert id
                // names the watched prompt rather than a particular poll.
                assert!(super::idle(state, &watch.record).await);
                let intents = alerts().await;
                assert_eq!(intents.len(), 1);
                assert_eq!(intents[0].dedupe_key, format!("peer-idle:{target}:brief"));
                assert_eq!(intents[0].category, Category::Input);
            } else {
                assert_eq!(queue.len(), 1);
                assert_eq!(queue[0].cmid.as_deref(), Some(saved[0].cmid.as_str()));
                assert!(queue[0].text.contains("no activity for 30 minutes"));
                assert!(alerts().await.is_empty());
            }
        }
        stop.send(true).unwrap();
        writer.await.unwrap();
    }

    #[test]
    fn peer_watch_machine_offline_alert_requires_fifteen_continuous_minutes_and_fires_once() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut offline = Offline::default();
        assert!(!offline.alert_due(true, at(0)));
        assert!(!offline.alert_due(true, at(899)));
        assert!(!offline.alert_due(false, at(900)));
        assert!(!offline.alert_due(true, at(901)));
        assert!(!offline.alert_due(true, at(1800)));
        assert!(offline.alert_due(true, at(1801)));
        offline.alerted = true;
        assert!(!offline.alert_due(true, at(1802)));
        assert!(!offline.alert_due(false, at(1810)));
        assert!(!offline.alert_due(true, at(1811)));
        assert!(!offline.alert_due(true, at(2711)));
    }
}
