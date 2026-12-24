//! User-facing Clear conversation, durable first.
//!
//! The store deletes the transcript, forgets the native id and records the
//! restart fence ([`super::runtime_epoch_fence`]) in one acknowledged
//! transaction before the Hub changes anything. If that write fails, the
//! transcript, the native id and the current worker stay as they were: there
//! is no fence and no reset. Only after the commit does the Hub advance its
//! fence, clear its memory and mark the divider, and the caller replace the
//! worker.

use super::hub_managed_calls::StoreAckRx;
use super::rule_inputs::rule_now;
use super::{Hub, Session, StoreWrite};
use crate::matrix_session_rules::{Rules, clear};

impl Hub {
    /// Enqueue the combined durable Clear and change nothing else except the
    /// pending latch: until [`Self::end_clear_conversation`], queued prompts
    /// wait (they would otherwise reach the worker being replaced) and Steer is
    /// refused. `Ok(None)`: no durable store is attached (memory-only mode),
    /// so there is nothing to wait for.
    ///
    /// # Errors
    /// When the store queue refuses the write; nothing changed.
    pub fn begin_clear_conversation(
        &self,
        session_id: &str,
    ) -> Result<Option<(StoreAckRx, ClearCommit)>, String> {
        self.begin_clear_discarding(session_id, None)
    }

    /// [`Self::begin_clear_conversation`] that also records, in the same
    /// transaction, that `discarded_worker` (the worker epoch this Clear
    /// replaces) never acts for the session again ([`Self::cleared_workers`]),
    /// so the fence survives a Controller restart before the worker is
    /// replaced.
    ///
    /// # Errors
    /// When the store queue refuses the write; nothing changed.
    pub fn begin_clear_discarding(
        &self,
        session_id: &str,
        discarded_worker: Option<&str>,
    ) -> Result<Option<(StoreAckRx, ClearCommit)>, String> {
        let (native, turn_lost) = {
            let mut sessions = self.inner.sessions.lock();
            let session = sessions
                .get_mut(session_id)
                .ok_or("session no longer exists")?;
            let standing = clear::Standing {
                unavailable: self.execution_changing(session_id)
                    || session.trash_pending
                    || session.meta.trashed_at_ms.is_some()
                    || session.cold_tail.is_some(),
                captures: session.lineage_pins,
            };
            // Under the sessions lock, with the latch: a widget write
            // admitted before this point sees another epoch under its order.
            self.settle_clear(session_id, session, clear::Command::Begin { standing })
                .map_err(|refusal| refusal.to_string())?;
            // Decided with the latch: owner prompts wait from here on.
            let turn_lost = Self::owner_turn_lost_of(session_id, session);
            (session.meta.agent_session_id.clone(), turn_lost)
        };
        let Some(tx) = self.inner.store_tx.as_ref() else {
            return Ok(None);
        };
        let fence = self.fence_discarding(session_id, native);
        let cleared_worker =
            discarded_worker.map(|epoch| self.worker_fence_discarding(session_id, epoch));
        let (ack_id, rx) = self.inner.store_acks.allocate();
        let merged_fence = std::sync::Arc::new(parking_lot::Mutex::new(None));
        self.inner
            .store_acks
            .register_clear_fence(ack_id, &merged_fence);
        let sent = tx.send(StoreWrite::ClearEvents {
            session_id: session_id.to_owned(),
            calls_before_ms: chrono::Utc::now().timestamp_millis(),
            fence: Some(fence.clone()),
            ack_id: Some(ack_id),
            turn_lost: turn_lost.clone(),
            cleared_worker: cleared_worker.clone(),
        });
        if !sent {
            self.inner.store_acks.cancel(ack_id);
            self.end_clear_conversation(session_id);
            return Err("Clear was not saved: the durable store queue is unavailable".into());
        }
        self.begin_ledger_clear(session_id);
        Ok(Some((
            rx,
            ClearCommit {
                fence,
                merged_fence,
                turn_lost,
                cleared_worker,
            },
        )))
    }

    /// Apply a committed Clear (or a memory-only one) to the Hub: advance the
    /// fence, forget usage and the native id, clear the transcript and drop
    /// the divider. A native id reported after the commit is fenced and
    /// persisted with its own transaction.
    pub fn finish_clear_conversation(&self, session_id: &str, commit: Option<ClearCommit>) {
        // Before the transcript goes, so no admission sees one without it.
        let turn_lost = match &commit {
            Some(commit) => commit.turn_lost.clone(),
            None => self.owner_turn_lost(session_id),
        };
        self.apply_owner_turn_lost(turn_lost);
        // Committed with the transcript deletion: only memory changes here.
        if let Some((key, workers)) = commit
            .as_ref()
            .and_then(|commit| commit.cleared_worker.clone())
        {
            self.with_settings_mut(|settings| Self::commit_setting_locked(settings, key, workers));
        }
        if let Some(commit) = &commit
            && let Some(merged) = commit.merged_fence.lock().clone()
        {
            self.with_settings_mut(|settings| {
                Self::commit_setting_locked(settings, commit.fence.0.clone(), merged)
            });
        }
        let (fence_key, fence) = self.reset_context(session_id, commit.is_none());
        if let Some(commit) = commit
            && commit
                .merged_fence
                .lock()
                .as_ref()
                .unwrap_or(&commit.fence.1)
                != &fence
            && let Some(tx) = self.inner.store_tx.as_ref()
        {
            let _ = tx.send(StoreWrite::ClearAgentSession {
                session_id: session_id.to_owned(),
                fence_key,
                fence,
            });
        }
        if let Some(session) = self.inner.sessions.lock().get_mut(session_id) {
            session.unpersisted_min_seq = None;
        }
        self.clear_transcript_memory(session_id);
        self.retire_sol_delegation_context(session_id);
        self.mark_context_cleared(session_id);
    }
}

impl Hub {
    /// A committed native context boundary retires both the old opt-in
    /// marker and any guidance claim/delivery. Keep the legacy schema and
    /// revision/epoch for older releases, but never create a row for a fresh
    /// session. The two in-memory transitions and their FIFO writes are
    /// ordered together with agent-output confirmations.
    pub fn retire_sol_delegation_context(&self, session_id: &str) {
        use crate::sol_delegation_delivery::{self, DeliveryState, LegacySetting};
        self.with_settings_mut(|settings| {
            let setting_key = sol_delegation_delivery::setting_key(session_id);
            let delivery_key = sol_delegation_delivery::key(session_id);
            let writes = [
                (
                    setting_key.clone(),
                    settings.get(&setting_key).cloned().and_then(|raw| {
                        if raw.is_null() {
                            return None;
                        }
                        Some(LegacySetting::decode(raw).map_or(
                            serde_json::Value::Null,
                            |mut setting| {
                                if setting.enabled {
                                    setting.enabled = false;
                                    setting.revision = setting.revision.saturating_add(1);
                                }
                                serde_json::json!(setting)
                            },
                        ))
                    }),
                ),
                (
                    delivery_key.clone(),
                    settings.get(&delivery_key).cloned().and_then(|raw| {
                        if raw.is_null() {
                            return None;
                        }
                        Some(serde_json::from_value::<DeliveryState>(raw).map_or(
                            serde_json::Value::Null,
                            |mut state| {
                                sol_delegation_delivery::reset_on_boundary(&mut state);
                                serde_json::json!(state)
                            },
                        ))
                    }),
                ),
            ];
            for (key, value) in writes {
                if let Some(value) = value
                    && settings.get(&key) != Some(&value)
                {
                    settings.insert(key.clone(), value.clone());
                    if let Some(tx) = self.inner.store_tx.as_ref() {
                        let _ = tx.send(StoreWrite::PutSetting { key, value });
                    }
                }
            }
        });
    }

    /// Reconcile an old delivery claim with a carrying echo and agent output.
    /// A late confirmation cannot overwrite state retired at a boundary.
    pub(super) fn update_sol_delegation_delivery(
        &self,
        session_id: &str,
        update: impl FnOnce(&mut crate::sol_delegation_delivery::DeliveryState) -> bool,
    ) {
        let key = crate::sol_delegation_delivery::key(session_id);
        let Some(expected) = self.setting(&key) else {
            return;
        };
        let Ok(mut state) = serde_json::from_value(expected.clone()) else {
            return;
        };
        if !update(&mut state) {
            return;
        }
        let value = serde_json::json!(state);
        self.with_settings_mut(|settings| {
            if settings.get(&key) == Some(&expected) {
                settings.insert(key.clone(), value.clone());
                if let Some(tx) = self.inner.store_tx.as_ref() {
                    let _ = tx.send(StoreWrite::PutSetting { key, value });
                }
            }
        });
    }

    /// Lift the pending latch once the Clear failed, or committed and its
    /// worker replacement was requested, and drain what waited.
    pub fn end_clear_conversation(&self, session_id: &str) {
        if let Some(session) = self.inner.sessions.lock().get_mut(session_id) {
            let _ended = self.settle_clear(session_id, session, clear::Command::End);
            // Unless it was applied.
            self.end_ledger_clear(session_id, session, false);
        }
        self.end_actor_clear(session_id);
        self.try_drain(session_id);
    }

    /// The user Clears begun for this session, or `None` while one is
    /// pending (or the session is gone). A widget write captures it at the
    /// gateway, before the worker grant is checked and before any wait, and
    /// commits only while it is unchanged under its session's widget write
    /// order (docs/widgets.md): a Clear that began after the
    /// capture refuses the write, and one that finished before it replaced
    /// the worker whose grant the gateway then checked.
    #[must_use]
    pub fn clear_epoch(&self, session_id: &str) -> Option<ClearEpoch> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        self.clear_state(session_id, session)
            .epoch()
            .map(ClearEpoch)
    }

    fn clear_state(&self, session_id: &str, session: &Session) -> clear::State {
        let begun = self.inner.clear_epochs.lock().get(session_id).copied();
        clear::State {
            clearing: session.clear_pending,
            begun: begun.unwrap_or_default(),
        }
    }

    fn settle_clear(
        &self,
        session_id: &str,
        session: &mut Session,
        command: clear::Command,
    ) -> Result<(), clear::Refusal> {
        let state = self.clear_state(session_id, session);
        let next = clear::Clear::decide(&state, command, rule_now())?.state;
        session.clear_pending = next.clearing;
        if next.begun != state.begun {
            let mut begun = self.inner.clear_epochs.lock();
            begun.insert(session_id.to_owned(), next.begun);
        }
        Ok(())
    }

    /// A user Clear is committing for this session.
    #[must_use]
    pub fn clear_pending(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|session| session.clear_pending)
    }
}

/// How many user Clears had begun for a session when a widget write was
/// admitted at the gateway ([`Hub::clear_epoch`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearEpoch(u64);

/// The fence a durable Clear committed.
pub struct ClearCommit {
    merged_fence: std::sync::Arc<parking_lot::Mutex<Option<serde_json::Value>>>,
    fence: (String, serde_json::Value),
    turn_lost: super::owner_turn_loss::TurnLost,
    cleared_worker: Option<(String, serde_json::Value)>,
}

fn cleared_worker_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        super::settings_keys::SESSION_CLEARED_WORKER_PREFIX
    )
}

impl Hub {
    /// The worker epochs committed Clears of this session discarded, as
    /// persisted with them (so also after a Controller restart): the
    /// managed-call gateway never issues or authorizes a grant for one.
    #[must_use]
    pub fn cleared_workers(&self, session_id: &str) -> Vec<String> {
        self.setting(&cleared_worker_key(session_id))
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    /// The setting a Clear discarding `epoch` persists; changes nothing.
    fn worker_fence_discarding(
        &self,
        session_id: &str,
        epoch: &str,
    ) -> (String, serde_json::Value) {
        let mut workers = self.cleared_workers(session_id);
        clear::discard(&mut workers, Some(epoch.to_owned()), clear::WORKERS_KEPT);
        (cleared_worker_key(session_id), serde_json::json!(workers))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Event, PersistenceHealth, SessionOrigin, Status, StoreReceiver, StoreSink};
    use super::*;
    use std::sync::Arc;

    fn hub_with_writes() -> (Hub, StoreReceiver) {
        let (sink, mut rx) = StoreSink::channel(64, Arc::new(PersistenceHealth::default()));
        let hub = Hub::with_store(Some(sink));
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            SessionOrigin::Web,
            false,
        );
        hub.set_agent_session_id("s", "native-1".to_owned());
        hub.push(
            "s",
            Event::Update {
                update: serde_json::json!({"sessionUpdate": "plan", "entries": []}),
            },
        );
        assert!(hub.admit_runtime_epoch("s", "old", Some("native-1")));
        while rx.try_recv().is_ok() {}
        (hub, rx)
    }

    #[tokio::test]
    async fn hub_installs_the_merged_fence_returned_by_clear() {
        let (hub, mut writes) = hub_with_writes();
        let (ack, commit) = hub.begin_clear_conversation("s").unwrap().unwrap();
        let StoreWrite::ClearEvents {
            ack_id: Some(id), ..
        } = writes.try_recv().unwrap()
        else {
            panic!("Clear write")
        };
        hub.store_ack_sink()
            .complete_clear_fence(id, serde_json::json!(["native-1", "retired-native"]));
        hub.store_ack_sink().complete(id, Ok(true));
        assert!(ack.await.unwrap().unwrap());
        hub.finish_clear_conversation("s", Some(commit));
        assert_eq!(
            hub.setting("session_cleared_native:s"),
            Some(serde_json::json!(["native-1", "retired-native"]))
        );
    }

    #[tokio::test]
    async fn a_failed_clear_write_changes_nothing() {
        let (hub, mut rx) = hub_with_writes();
        let marker_key = crate::sol_delegation_delivery::setting_key("s");
        let delivery_key = crate::sol_delegation_delivery::key("s");
        let marker = serde_json::json!({"schema":1,"revision":4,"enabled":true});
        let delivery = serde_json::json!({"epoch":2,"delivered":true,"claimed":null});
        hub.load_settings(vec![
            (marker_key.clone(), marker.clone()),
            (delivery_key.clone(), delivery.clone()),
        ]);
        let before = hub.session_info("s").unwrap().event_count;
        let (ack, _commit) = hub.begin_clear_conversation("s").unwrap().unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(StoreWrite::ClearEvents { fence: Some((_, fence)), ack_id: Some(_), .. })
                if fence == serde_json::json!(["native-1"])
        ));
        hub.store_ack_sink().fail_all("disk full");
        assert!(matches!(ack.await, Ok(Err(_))));
        // The caller stops here: no fence, no reset.
        let info = hub.session_info("s").unwrap();
        assert_eq!(info.event_count, before);
        assert_eq!(info.meta.agent_session_id.as_deref(), Some("native-1"));
        assert!(hub.admit_runtime_epoch("s", "old", Some("native-1")));
        assert!(rx.try_recv().is_err(), "nothing else was written");
        assert_eq!(hub.setting(&marker_key), Some(marker));
        assert_eq!(hub.setting(&delivery_key), Some(delivery));
    }

    /// The gateway's capture: refused while a Clear is pending, and changed
    /// by every Clear that began since, whether or not it committed.
    #[tokio::test]
    async fn every_begun_clear_changes_the_widget_write_epoch() {
        let (hub, _rx) = hub_with_writes();
        let before = hub.clear_epoch("s").unwrap();
        assert_eq!(hub.clear_epoch("s"), Some(before));
        let (ack, _commit) = hub.begin_clear_conversation("s").unwrap().unwrap();
        assert_eq!(hub.clear_epoch("s"), None, "refused while Clear is pending");
        hub.store_ack_sink().fail_all("disk full");
        assert!(matches!(ack.await, Ok(Err(_))));
        hub.end_clear_conversation("s");
        let after = hub.clear_epoch("s").unwrap();
        assert_ne!(
            after, before,
            "a failed Clear still ends earlier admissions"
        );
        assert_eq!(hub.clear_epoch("gone"), None);
    }

    #[tokio::test]
    async fn a_committed_clear_applies_without_a_second_native_write() {
        let (hub, mut rx) = hub_with_writes();
        let (_ack, commit) = hub.begin_clear_conversation("s").unwrap().unwrap();
        let _ = rx.try_recv();
        hub.finish_clear_conversation("s", Some(commit));
        let info = hub.session_info("s").unwrap();
        assert_eq!(info.meta.agent_session_id, None);
        assert!(!hub.admit_runtime_epoch("s", "old", Some("native-1")));
        while let Ok(write) = rx.try_recv() {
            assert!(
                !matches!(
                    write,
                    StoreWrite::ClearAgentSession { .. } | StoreWrite::ClearEvents { .. }
                ),
                "the committed Clear was written again"
            );
        }
    }

    /// A Clear of history the Hub never read for the owner's turn records
    /// that in its own transaction, and in memory before the transcript goes;
    /// one whose absence of an owner turn was confirmed records nothing.
    #[tokio::test]
    async fn a_clear_of_unread_history_records_the_lost_owner_turn() {
        let (hub, mut rx) = hub_with_writes();
        hub.inner
            .sessions
            .lock()
            .get_mut("s")
            .unwrap()
            .reached_start = false;
        let (_ack, commit) = hub.begin_clear_conversation("s").unwrap().unwrap();
        let key = format!(
            "{}s",
            super::super::settings_keys::SESSION_OWNER_TURN_LOST_PREFIX
        );
        let last = hub.last_event_seq("s").unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(StoreWrite::ClearEvents { turn_lost: Some((written, seq)), .. })
                if written == key && seq == serde_json::json!(last)
        ));
        assert_eq!(hub.setting(&key), None, "nothing changes before the commit");
        hub.finish_clear_conversation("s", Some(commit));
        assert_eq!(hub.setting(&key), Some(serde_json::json!(last)));
        hub.end_clear_conversation("s");

        let (hub, mut rx) = hub_with_writes();
        hub.inner
            .sessions
            .lock()
            .get_mut("s")
            .unwrap()
            .reached_start = false;
        hub.confirm_no_owner_turn("s");
        let _ = hub.begin_clear_conversation("s").unwrap().unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(StoreWrite::ClearEvents {
                turn_lost: None,
                ..
            })
        ));
    }

    fn submit_during_clear(hub: &Hub) -> tokio::sync::mpsc::Receiver<super::super::DispatchReq> {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        hub.set_status("s", Status::Running, None);
        rx
    }

    #[tokio::test]
    async fn a_prompt_sent_during_a_clear_waits_for_the_new_context() {
        let (hub, mut writes) = hub_with_writes();
        let mut dispatched = submit_during_clear(&hub);
        let (_ack, commit) = hub.begin_clear_conversation("s").unwrap().unwrap();
        assert!(hub.clear_pending("s"));
        hub.submit(
            "s",
            "next".into(),
            vec![],
            Some("cmid-next".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(
            dispatched.try_recv().is_err(),
            "dispatched into the old context"
        );
        let _ = writes.try_recv();
        hub.finish_clear_conversation("s", Some(commit));
        // Still held between the commit and the worker replacement.
        assert!(dispatched.try_recv().is_err());
        hub.end_clear_conversation("s");
        let request = dispatched.try_recv().expect("dispatched after the Clear");
        assert_eq!(request.cmid.as_deref(), Some("cmid-next"));
        assert_eq!(hub.session_info("s").unwrap().meta.agent_session_id, None);
        assert!(!hub.clear_pending("s"));
    }

    #[tokio::test]
    async fn a_prompt_sent_during_a_failed_clear_reaches_the_unchanged_session() {
        let (hub, _writes) = hub_with_writes();
        let mut dispatched = submit_during_clear(&hub);
        let (ack, _commit) = hub.begin_clear_conversation("s").unwrap().unwrap();
        hub.submit(
            "s",
            "next".into(),
            vec![],
            Some("cmid-next".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert!(dispatched.try_recv().is_err());
        hub.store_ack_sink().fail_all("disk full");
        assert!(matches!(ack.await, Ok(Err(_))));
        hub.end_clear_conversation("s");
        let request = dispatched
            .try_recv()
            .expect("dispatched after the failed Clear");
        assert_eq!(request.cmid.as_deref(), Some("cmid-next"));
        assert_eq!(
            hub.session_info("s")
                .unwrap()
                .meta
                .agent_session_id
                .as_deref(),
            Some("native-1")
        );
    }

    #[tokio::test]
    async fn failed_clear_preserves_unpersisted_min_seq_until_committed_clear() {
        let (hub, mut writes) = hub_with_writes();
        hub.inner
            .sessions
            .lock()
            .get_mut("s")
            .unwrap()
            .unpersisted_min_seq = Some(0);
        let (ack, _commit) = hub.begin_clear_conversation("s").unwrap().unwrap();
        let _ = writes.try_recv();
        hub.store_ack_sink().fail_all("disk full");
        assert!(matches!(ack.await, Ok(Err(_))));
        hub.end_clear_conversation("s");
        assert_eq!(
            hub.inner
                .sessions
                .lock()
                .get("s")
                .unwrap()
                .unpersisted_min_seq,
            Some(0),
            "failed Clear must keep dropped-event marker so forks refuse incomplete prefix"
        );
        let (_ack2, commit2) = hub.begin_clear_conversation("s").unwrap().unwrap();
        let _ = writes.try_recv();
        hub.finish_clear_conversation("s", Some(commit2));
        hub.end_clear_conversation("s");
        assert_eq!(
            hub.inner
                .sessions
                .lock()
                .get("s")
                .unwrap()
                .unpersisted_min_seq,
            None,
            "committed Clear discards the old transcript and resets the dropped-event marker"
        );
    }
}
