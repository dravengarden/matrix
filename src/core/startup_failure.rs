//! Distinguish failed first launches from crashes that cut off real work.
//! The proof is monotonic within a session lifetime (even across Clear).
use super::{Envelope, Event, Hub, Session, SessionMeta, Status, StoreWrite, settings_keys};
use crate::prompt_origin::DeliveryOrigin;

pub(super) fn turn_status(status: Status) -> bool {
    matches!(status, Status::Busy | Status::Interrupted)
}

fn turn_event(event: &Event) -> bool {
    // ACP capabilities/configuration can arrive during the handshake without
    // a turn. Busy and Interrupted lifecycle edges, on the other hand, prove
    // work began even if a provider died before echoing its prompt.
    match event {
        Event::Lifecycle { status, .. } => turn_status(*status),
        other => super::counts_as_activity(other),
    }
}

impl Session {
    pub(super) fn startup_failed(&self) -> bool {
        self.startup_history_only
            && self.meta.status == Status::Crashed
            && self.meta.parent_session_id.is_some()
            && self.meta.forked_from.is_none()
            && self.meta.continued_from.is_none()
            && !self.meta.is_orchestrated_child()
            && !self.meta.system
            && self.meta.trigger.is_none()
            && self.meta.execution_binding.as_ref().is_none_or(|binding| {
                binding.managed().is_none() && binding.automation_run().is_none()
            })
    }

    /// Only an untouched initial delegation may be left in the queue. Keep
    /// the prompt frozen in Trash, like any other trashed session's queue, so
    /// Restore can retry it and the original peer watch can still report why
    /// it never ran. Do not drop even a seemingly redundant owner edit.
    pub(super) fn can_auto_trash_startup_failure(&self) -> bool {
        let Some(parent) = self.meta.parent_session_id.as_deref() else {
            return false;
        };
        let from_parent = |origin: Option<&DeliveryOrigin>| match origin {
            // Historical queue rows did not carry typed delivery provenance.
            None => true,
            Some(DeliveryOrigin::Peer { from_session }) => from_session == parent,
            _ => false,
        };
        self.startup_failed()
            && !self.meta.closing
            && self.meta.trashed_at_ms.is_none()
            && !self.trash_pending
            && !self.worker_background.worker_pinned()
            && !self.in_flight
            && self.active_turn_id.is_none()
            && self.dispatch_pending.is_none()
            && self.durable_handoff_head.is_none()
            && self.delivery_hold.is_none()
            && !self.clear_pending
            && !self.handoff_fences.blocks_dispatch()
            && !self.native_fork_staging
            && self.editing.is_none()
            && self.steer_reservations.is_empty()
            && self.reserved_recovery_cmids.is_empty()
            && self.in_flight_dispatch_cmids.is_empty()
            && self.dispatched_cmids.iter().all(|row| {
                crate::runtime_wire::delegation_goal::is_creation_prompt(
                    &self.meta.id,
                    Some(&row.cmid),
                )
            })
            && self.dispatched_origins.values().all(|record| {
                crate::runtime_wire::delegation_goal::is_creation_prompt(
                    &self.meta.id,
                    Some(&record.cmid),
                ) && from_parent(Some(&record.origin))
                    && from_parent(Some(&record.trigger))
            })
            && self.drafts.is_empty()
            && self.queue.len() <= 1
            && self.queue.iter().all(|row| {
                crate::runtime_wire::delegation_goal::is_creation_prompt(
                    &self.meta.id,
                    row.cmid.as_deref(),
                ) && from_parent(row.origin.as_ref())
                    && from_parent(row.initiator.as_ref())
                    && row.schedule.is_none()
                    && row.explicit.is_none()
            })
    }

    /// Called on raw events, before the history reducer can omit or coalesce
    /// a delta. Report a changed projection even if status/attention did not
    /// change (e.g. a late worker echo after a crash).
    pub(super) fn observe_startup_history(&mut self, event: &Event) -> bool {
        let before = self.startup_failed();
        self.startup_history_only &= !turn_event(event);
        before != self.startup_failed()
    }
}

/// A complete sequence suffix proves absence of work; a cleared transcript,
/// missing/corrupt row or a cut hot prefix without a checkpoint does not.
/// The watermark advances even for canonicalized-away raw events.
fn only_startup_since(log: &[Envelope], after: u64, next_seq: u64) -> bool {
    if after > next_seq {
        return false;
    }
    let suffix = log.iter().filter(|entry| entry.seq >= after);
    let mut next = after;
    for entry in suffix {
        if entry.seq != next || turn_event(&entry.event) {
            return false;
        }
        next = next.saturating_add(1);
    }
    next == next_seq
}

impl Hub {
    pub(super) fn restored_startup_history(
        &self,
        meta: &SessionMeta,
        log: &[Envelope],
        event_count: u64,
        reached_start: bool,
        next_seq: u64,
    ) -> bool {
        if turn_status(meta.status) || log.iter().any(|entry| turn_event(&entry.event)) {
            return false;
        }
        // Old rows have no checkpoint. Their already-loaded, bounded lifetime
        // log suffices when complete. Unknown older history fails closed.
        if reached_start && event_count == log.len() as u64 && only_startup_since(log, 0, next_seq)
        {
            return true;
        }
        self.setting(&format!(
            "{}{id}",
            settings_keys::SESSION_STARTUP_HISTORY_PREFIX,
            id = meta.id
        ))
        .and_then(|value| value.as_u64())
        .is_some_and(|through| only_startup_since(log, through, next_seq))
    }

    /// A failed launch is rare: checkpoint its proven prefix once, after the
    /// corresponding event write, instead of scanning SQL history at every
    /// Controller restore. Subsequent work advances the durable watermark and
    /// cannot be mistaken for this prefix, even if Clear removes the events.
    /// Called under sessions.lock(), before another turn can start.
    pub(super) fn checkpoint_startup_history(&self, session: &Session) {
        if !session.startup_failed() {
            return;
        }
        let key = format!(
            "{}{id}",
            settings_keys::SESSION_STARTUP_HISTORY_PREFIX,
            id = session.meta.id
        );
        let value = serde_json::json!(session.next_seq);
        if self
            .inner
            .settings
            .lock()
            .insert(key.clone(), value.clone())
            .as_ref()
            == Some(&value)
        {
            return;
        }
        if let Some(tx) = &self.inner.store_tx {
            let _ = tx.send(StoreWrite::PutSetting { key, value });
        }
    }
}

/// A persisted, one-shot reason to retire this exact failed launch. A notice
/// is armed before enqueue, but is not a cleanup authorization until its
/// recipient has echoed it and completed a turn. A superseding creation or a
/// confirmed inline completion already supplies that authorization.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct CleanupIntent {
    parent: String,
    next_seq: u64,
    notice_cmid: Option<String>,
    #[serde(default)]
    restored: bool,
}

/// A candidate for the existing reversible Trash transaction.
pub struct StartupFailureCleanup {
    pub session_id: String,
    pub parent_id: String,
    pub owner_user_id: Option<String>,
    pub next_seq: u64,
    pub notice_cmid: Option<String>,
}

fn cleanup_key(id: &str) -> String {
    format!("{}{id}", settings_keys::SESSION_STARTUP_CLEANUP_PREFIX)
}

fn cleanup_intent(value: Option<&serde_json::Value>) -> Option<CleanupIntent> {
    serde_json::from_value(value?.clone()).ok()
}

impl Hub {
    /// The initial failure watch may belong only to this child's own parent.
    /// A later retry cannot reuse the outcome of an earlier lifecycle.
    pub fn startup_failure_revision(
        &self,
        child: &str,
        parent: &str,
        owner: Option<&str>,
    ) -> Option<u64> {
        let sessions = self.inner.sessions.lock();
        let child = sessions.get(child)?;
        (child.startup_failed()
            && child
                .meta
                .parent_session_id
                .as_deref()
                .is_some_and(|creator| {
                    creator == parent || self.continues_locked(&sessions, parent, creator)
                })
            && child.meta.owner_user_id.as_deref() == owner
            && sessions
                .get(parent)
                .is_some_and(|p| p.meta.owner_user_id.as_deref() == owner))
        .then_some(child.next_seq)
    }

    /// Record a notice's actual (possibly batched) delivery identity before
    /// it reaches the parent, so a fast turn or Controller restart cannot
    /// race ahead of cleanup tracking.
    pub fn note_startup_failure_cleanup(
        &self,
        child: &str,
        parent: &str,
        owner: Option<&str>,
        next_seq: u64,
        notice_cmid: Option<&str>,
    ) {
        let sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get(child) else {
            return;
        };
        if session.next_seq != next_seq
            || !session.can_auto_trash_startup_failure()
            || session.meta.parent_session_id.as_deref() != Some(parent)
            || session.meta.owner_user_id.as_deref() != owner
            || !sessions
                .get(parent)
                .is_some_and(|p| p.meta.owner_user_id.as_deref() == owner)
        {
            return;
        }
        self.arm_startup_cleanup(session, parent, notice_cmid);
    }

    /// Called only after a successful Agent API creation recorded its task
    /// contract. Matching task IDs in different parents are unrelated.
    pub fn note_superseded_startup_failures(&self, parent: &str, replacement: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        let Some(new) = sessions.get(replacement) else {
            return false;
        };
        let Some(task) = new
            .meta
            .delegation_task_id
            .as_deref()
            .filter(|task| !task.trim().is_empty())
        else {
            return false;
        };
        if new.meta.parent_session_id.as_deref() != Some(parent)
            || new.meta.trashed_at_ms.is_some()
            || new.meta.closing
            || !sessions
                .get(parent)
                .is_some_and(|p| p.meta.owner_user_id == new.meta.owner_user_id)
        {
            return false;
        }
        let mut armed = false;
        for session in sessions.values() {
            if session.meta.id != replacement
                && session.meta.parent_session_id.as_deref() == Some(parent)
                && session.meta.owner_user_id == new.meta.owner_user_id
                && session.meta.delegation_task_id.as_deref() == Some(task)
                && session.meta.created_at_ms <= new.meta.created_at_ms
                && session.can_auto_trash_startup_failure()
            {
                armed |= self.arm_startup_cleanup(session, parent, None);
            }
        }
        armed
    }

    fn arm_startup_cleanup(
        &self,
        session: &Session,
        parent: &str,
        notice_cmid: Option<&str>,
    ) -> bool {
        let key = cleanup_key(&session.meta.id);
        let mut settings = self.inner.settings.lock();
        if let Some(prior) = cleanup_intent(settings.get(&key))
            && prior.next_seq == session.next_seq
            && (prior.restored
                || prior.notice_cmid.is_none()
                || prior.notice_cmid.as_deref() == notice_cmid)
        {
            return false;
        }
        let value = serde_json::to_value(CleanupIntent {
            parent: parent.to_owned(),
            next_seq: session.next_seq,
            notice_cmid: notice_cmid.map(str::to_owned),
            restored: false,
        })
        .expect("cleanup intent serializes");
        settings.insert(key.clone(), value.clone());
        if let Some(tx) = &self.inner.store_tx {
            let _ = tx.send(StoreWrite::PutSetting { key, value });
        }
        true
    }

    /// An explicit Restore wins over the old failure notice and superseding
    /// attempt. Persist the tombstone before restoring the Trash row, even if
    /// a late watch recovery would try to arm the same failure again.
    pub(super) fn suppress_restored_startup_cleanup(&self, session: &Session) {
        if !session.startup_failed() {
            return;
        }
        let key = cleanup_key(&session.meta.id);
        let value = serde_json::to_value(CleanupIntent {
            parent: session
                .meta
                .parent_session_id
                .clone()
                .expect("startup-failed child"),
            next_seq: session.next_seq,
            notice_cmid: None,
            restored: true,
        })
        .expect("cleanup intent serializes");
        self.inner
            .settings
            .lock()
            .insert(key.clone(), value.clone());
        if let Some(tx) = &self.inner.store_tx {
            let _ = tx.send(StoreWrite::PutSetting { key, value });
        }
    }

    pub(super) fn startup_cleanup_is_current(&self, session: &Session, next_seq: u64) -> bool {
        let settings = self.inner.settings.lock();
        cleanup_intent(settings.get(&cleanup_key(&session.meta.id))).is_some_and(|intent| {
            !intent.restored
                && intent.next_seq == next_seq
                && session.meta.parent_session_id.as_deref() == Some(intent.parent.as_str())
        })
    }

    pub fn startup_failure_cleanup_candidates(
        &self,
        parent: Option<&str>,
    ) -> Vec<StartupFailureCleanup> {
        let sessions = self.inner.sessions.lock();
        let settings = self.inner.settings.lock();
        sessions
            .values()
            .filter_map(|session| {
                if !session.can_auto_trash_startup_failure()
                    || parent.is_some_and(|parent| {
                        session.meta.parent_session_id.as_deref() != Some(parent)
                    })
                {
                    return None;
                }
                let intent = cleanup_intent(settings.get(&cleanup_key(&session.meta.id)))?;
                if intent.restored
                    || intent.next_seq != session.next_seq
                    || session.meta.parent_session_id.as_deref() != Some(intent.parent.as_str())
                    || !sessions
                        .get(&intent.parent)
                        .is_some_and(|p| p.meta.owner_user_id == session.meta.owner_user_id)
                {
                    return None;
                }
                Some(StartupFailureCleanup {
                    session_id: session.meta.id.clone(),
                    parent_id: intent.parent,
                    owner_user_id: session.meta.owner_user_id.clone(),
                    next_seq: intent.next_seq,
                    notice_cmid: intent.notice_cmid,
                })
            })
            .collect()
    }

    /// Trash keeps the original queue for inspection/retry. For a watch of
    /// the superseded launch, however, that queue is no longer pending work.
    /// Even a late worker snapshot changing Crashed to Exited cannot hide
    /// its failure from the parent.
    pub(super) fn initial_prompt_auto_trashed(&self, session: &Session, cmid: &str) -> bool {
        if !session.startup_history_only
            || session.meta.trashed_at_ms.is_none()
            || !crate::runtime_wire::delegation_goal::is_creation_prompt(
                &session.meta.id,
                Some(cmid),
            )
        {
            return false;
        }
        let settings = self.inner.settings.lock();
        cleanup_intent(settings.get(&cleanup_key(&session.meta.id)))
            .is_some_and(|intent| !intent.restored)
    }

    /// Has this actual peer notice been echoed and has its recipient finished
    /// a turn since? A queue ACK alone is not evidence the planner saw it.
    /// `None` means the answer may lie outside the retained log.
    pub fn startup_notice_consumed(&self, parent: &str, cmid: &str) -> Option<bool> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(parent)?;
        let mut echoed = false;
        for entry in &session.log {
            match &entry.event {
                Event::Update { update }
                    if entry.cmid.as_deref() == Some(cmid)
                        && update["sessionUpdate"] == "user_message_chunk"
                        && update["promptOrigin"]["actor"] == "cowboy"
                        && update["promptOrigin"]["source"] == "session_notice" =>
                {
                    echoed = true;
                }
                Event::TurnEnd { stop_reason, .. }
                    if echoed
                        && super::runtime_reconciliation::normal_turn_completion(stop_reason) =>
                {
                    return Some(true);
                }
                _ => {}
            }
        }
        (echoed
            || session.reached_start
            || session
                .queue
                .iter()
                .any(|row| row.cmid.as_deref() == Some(cmid)))
        .then_some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Outbound, SessionParentRelation};
    use crate::prompt_origin::RequestCaller;
    use serde_json::json;

    fn add(hub: &Hub, id: &str, parent: Option<&str>, created: i64) {
        let mut meta: SessionMeta = serde_json::from_value(json!({
            "id": id, "title": id, "provider": "codex", "cwd": "/tmp",
            "status": "exited", "created_at_ms": created,
        }))
        .unwrap();
        meta.parent_session_id = parent.map(str::to_owned);
        meta.parent_relation = parent.map(|_| SessionParentRelation::Delegation);
        meta.delegation_task_id = parent.map(|_| "task".into());
        assert!(hub.project_persisted_session(meta));
    }

    fn fail(hub: &Hub, id: &str) {
        hub.set_status(
            id,
            Status::Exited,
            Some("Ready; starts when a message is sent".into()),
        );
        hub.set_status(id, Status::Starting, None);
        hub.set_status(id, Status::Crashed, Some("before readiness".into()));
    }

    fn failed(hub: &Hub, id: &str) -> bool {
        hub.session_info(id).unwrap().meta.startup_failed
    }

    #[test]
    fn startup_failure_live_projection_clears_on_any_turn_evidence() {
        let hub = Hub::new();
        add(&hub, "parent", None, 0);
        fail(&hub, "parent");
        assert!(!failed(&hub, "parent"));
        for (index, event) in [
            Event::Update {
                update: json!({"sessionUpdate":"user_message_chunk"}),
            },
            Event::Update {
                update: json!({"sessionUpdate":"agent_message_chunk"}),
            },
            Event::Update {
                update: json!({"sessionUpdate":"tool_call","toolCallId":"tool"}),
            },
            Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
            Event::Lifecycle {
                status: Status::Busy,
                detail: None,
            },
        ]
        .into_iter()
        .enumerate()
        {
            let id = format!("child-{index}");
            add(&hub, &id, Some("parent"), 1);
            assert!(!failed(&hub, &id));
            hub.set_status(&id, Status::Starting, None);
            assert!(!failed(&hub, &id));
            hub.push(
                &id,
                Event::Update {
                    update: json!({"sessionUpdate":"current_mode_update"}),
                },
            );
            let mut rx = hub.subscribe();
            hub.set_status(&id, Status::Crashed, Some("launch failure".into()));
            assert!(failed(&hub, &id));
            assert!(
                hub.session_list_for_client(|_| true)
                    .iter()
                    .any(|m| m.id == id && m.startup_failed)
            );
            assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|f| matches!(
                f.outbound(), Outbound::SessionUpdated { session } if session.id == id && session.startup_failed
            )));
            hub.push(&id, event);
            assert!(!failed(&hub, &id));
            assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|f| matches!(
                f.outbound(), Outbound::SessionUpdated { session } if session.id == id && !session.startup_failed
            )));
            hub.clear_transcript(&id);
            fail(&hub, &id);
            assert!(!failed(&hub, &id), "Clear cannot erase lifetime evidence");
        }
        add(&hub, "retry", Some("parent"), 1);
        fail(&hub, "retry");
        hub.set_status("retry", Status::Starting, None);
        assert!(!failed(&hub, "retry"));
        hub.set_status("retry", Status::Busy, None);
        fail(&hub, "retry");
        assert!(!failed(&hub, "retry"));

        add(&hub, "fork", Some("parent"), 1);
        hub.set_forked_from("fork", Some("parent".into()));
        fail(&hub, "fork");
        assert!(!failed(&hub, "fork"));
    }

    #[test]
    fn startup_failure_proof_refuses_missing_history_and_fences_old_checkpoint() {
        let hub = Hub::new();
        add(&hub, "child", Some("parent"), 1);
        let meta = hub.session_info("child").unwrap().meta;
        let log = [Envelope {
            session_id: "child".into(),
            seq: 9,
            cmid: None,
            event: Event::Lifecycle {
                status: Status::Crashed,
                detail: None,
            },
        }];
        assert!(!hub.restored_startup_history(&meta, &log, 10, false, 10));
        assert!(!hub.restored_startup_history(&meta, &log, 1, true, 10));
        let key = format!("{}child", settings_keys::SESSION_STARTUP_HISTORY_PREFIX);
        hub.set_setting(key.clone(), json!(9));
        assert!(hub.restored_startup_history(&meta, &log, 10, false, 10));
        // A cleared turn or a corrupt/missing row makes the suffix incomplete.
        assert!(!hub.restored_startup_history(&meta, &log, 1, true, 11));
        hub.set_setting(key, json!(10));
        assert!(hub.restored_startup_history(&meta, &log, 10, false, 10));
        let mut worked = log.clone();
        worked[0].event = Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        };
        assert!(!hub.restored_startup_history(&meta, &worked, 10, false, 10));
    }

    #[test]
    fn startup_failure_reservation_rechecks_guard_and_restore_tombstone() {
        let hub = Hub::new();
        add(&hub, "parent", None, 0);
        add(&hub, "child", Some("parent"), 1);
        fail(&hub, "child");
        add(&hub, "replacement", Some("parent"), 2);
        assert!(hub.note_superseded_startup_failures("parent", "replacement"));
        let seq = hub.next_event_seq("child").unwrap();
        let actor = crate::session_folders::FolderActor::local();
        hub.add_draft(
            "child",
            "human work".into(),
            vec![],
            None,
            &RequestCaller::Person,
        );
        assert!(
            hub.reserve_startup_failure_trash(&actor, "child", seq, 100)
                .is_err()
        );
        hub.clear_drafts("child");
        let reservation = hub
            .reserve_startup_failure_trash(&actor, "child", seq, 100)
            .unwrap();
        assert!(
            hub.session_is_trashed("child"),
            "reservation fences dispatch before SQL"
        );
        hub.submit(
            "child",
            "late submit".into(),
            vec![],
            Some("late".into()),
            &RequestCaller::Person,
        );
        hub.add_draft(
            "child",
            "late draft".into(),
            vec![],
            Some("late-draft".into()),
            &RequestCaller::Person,
        );
        assert!(
            hub.queue_and_drafts("child", |_| true)
                .is_some_and(|(queue, drafts)| queue.is_empty() && drafts.is_empty())
        );
        assert!(
            hub.commit_reserved_trash(reservation, false)
                .sessions
                .contains(&"child".into())
        );
        hub.restore_items(&actor, &[], &["child".into()]).unwrap();
        assert!(
            hub.reserve_startup_failure_trash(&actor, "child", seq, 101)
                .is_err()
        );
        assert!(!hub.note_superseded_startup_failures("parent", "replacement"));
        assert!(!hub.session_is_trashed("child"));
        assert!(hub.startup_failure_cleanup_candidates(None).is_empty());
    }
}
