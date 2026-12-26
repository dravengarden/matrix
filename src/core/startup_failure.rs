//! Feeds [`crate::matrix_session_rules::startup`]: which first launches failed before
//! any work, and which of those may be retired to Trash.
use super::rule_inputs::{rule_now, rule_status};
use super::{Envelope, Event, Hub, Session, SessionMeta, Status, StoreWrite, settings_keys};
use crate::matrix_session_rules::startup::{
    self, CleanupIntent, Command, Evidence, Sender, Startup,
};
use crate::matrix_session_rules::{Outcome, Rules, settled};
use crate::prompt_origin::DeliveryOrigin;
use crate::runtime_wire::delegation_goal::is_creation_prompt;
use serde_json::Value;
use std::collections::HashMap;

pub(super) fn turn_status(status: Status) -> bool {
    startup::turn_status(rule_status(status))
}

fn evidence(event: &Event) -> Evidence {
    match event {
        Event::Lifecycle { status, .. } => Evidence::Lifecycle(rule_status(*status)),
        other if super::counts_as_activity(other) => Evidence::Activity,
        _ => Evidence::Metadata,
    }
}

fn decide(
    state: &startup::State,
    command: Command,
) -> Outcome<startup::State, startup::Event, crate::matrix_session_rules::Never> {
    settled(Startup::decide(state, command, rule_now()))
}

fn sender(origin: Option<&DeliveryOrigin>) -> Sender<'_> {
    match origin {
        // Historical queue rows did not carry typed delivery provenance.
        None => Sender::Unrecorded,
        Some(DeliveryOrigin::Peer { from_session }) => Sender::Session(from_session),
        Some(_) => Sender::Other,
    }
}

impl Session {
    fn launch(&self) -> startup::Launch<'_> {
        let meta = &self.meta;
        startup::Launch {
            status: rule_status(meta.status),
            parent: meta.parent_session_id.as_deref(),
            inherits_history: meta.forked_from.is_some() || meta.continued_from.is_some(),
            owned_elsewhere: meta.is_orchestrated_child()
                || meta.system
                || meta.trigger.is_some()
                || meta.execution_binding.as_ref().is_some_and(|binding| {
                    binding.managed().is_some() || binding.automation_run().is_some()
                }),
        }
    }

    pub(super) fn startup_failed(&self) -> bool {
        self.launch().failed(self.startup_history_only)
    }

    fn can_auto_trash_startup_failure(&self) -> bool {
        // The common case, before any prompt is described.
        if !self.startup_failed() {
            return false;
        }
        let creation = |cmid: Option<&str>| is_creation_prompt(&self.meta.id, cmid);
        let queue: Vec<_> = self
            .queue
            .iter()
            .map(|row| startup::Prompt {
                creation: creation(row.cmid.as_deref()),
                senders: [sender(row.origin.as_ref()), sender(row.initiator.as_ref())],
                customized: row.schedule.is_some() || row.explicit.is_some(),
            })
            .collect();
        let dispatched: Vec<_> = self
            .dispatched_cmids
            .iter()
            .map(|row| startup::Prompt {
                creation: creation(Some(&row.cmid)),
                senders: [Sender::Unrecorded; 2],
                customized: false,
            })
            .chain(
                self.dispatched_origins
                    .values()
                    .map(|record| startup::Prompt {
                        creation: creation(Some(&record.cmid)),
                        senders: [sender(Some(&record.origin)), sender(Some(&record.trigger))],
                        customized: false,
                    }),
            )
            .collect();
        let holdings = startup::Holdings {
            leaving: self.meta.closing || self.meta.trashed_at_ms.is_some() || self.trash_pending,
            engaged: self.worker_background.pinned()
                || self.in_flight
                || self.active_turn_id.is_some()
                || self.dispatch_pending.is_some()
                || self.durable_handoff_head.is_some()
                || self.delivery_hold.is_some()
                || self.clear_pending
                || self.handoff_fences.blocks_dispatch()
                || self.native_fork_staging
                || self.history_unavailable
                || self.editing.is_some()
                || !self.steer_reservations.is_empty()
                || !self.reserved_recovery_cmids.is_empty()
                || !self.in_flight_dispatch_cmids.is_empty(),
            drafts: self.drafts.len(),
            queue: &queue,
            dispatched: &dispatched,
        };
        startup::may_retire(self.startup_history_only, self.launch(), holdings)
    }

    /// Called on raw events, before the history reducer can omit or coalesce
    /// a delta. Report a changed projection even if status/attention did not
    /// change (e.g. a late worker echo after a crash).
    pub(super) fn observe_startup_history(&mut self, event: &Event) -> bool {
        if !self.startup_history_only {
            return false;
        }
        let before = self.startup_failed();
        let state = startup::State {
            unused: true,
            ..Default::default()
        };
        let evidence = evidence(event);
        self.startup_history_only = decide(&state, Command::Observe { evidence }).state.unused;
        before != self.startup_failed()
    }

    fn attempt(&self) -> startup::Attempt<'_> {
        startup::Attempt {
            id: &self.meta.id,
            parent: self.meta.parent_session_id.as_deref(),
            owner: self.meta.owner_user_id.as_deref(),
            task: self.meta.delegation_task_id.as_deref(),
            created_at_ms: self.meta.created_at_ms,
        }
    }
}

pub(super) fn checkpoint_key(id: &str) -> String {
    format!("{}{id}", settings_keys::SESSION_STARTUP_HISTORY_PREFIX)
}

fn cleanup_key(id: &str) -> String {
    format!("{}{id}", settings_keys::SESSION_STARTUP_CLEANUP_PREFIX)
}

fn cleanup_intent(settings: &HashMap<String, Value>, id: &str) -> Option<CleanupIntent> {
    serde_json::from_value(settings.get(&cleanup_key(id))?.clone()).ok()
}

/// The family's state, whose durable parts the Hub keeps in its settings.
fn state(session: &Session, settings: &HashMap<String, Value>) -> startup::State {
    startup::State {
        unused: session.startup_history_only,
        checkpoint: settings
            .get(&checkpoint_key(&session.meta.id))
            .and_then(Value::as_u64),
        cleanup: cleanup_intent(settings, &session.meta.id),
    }
}

impl Hub {
    /// An unreadable actor queue counts as a prompt until proven empty.
    pub(super) fn has_startup_prompt(&self, session: &Session) -> bool {
        self.waiting(session).queued != 0
            || !session.dispatched_cmids.is_empty()
            || !session.dispatched_origins.is_empty()
    }

    /// Only the actor could retire an actor session, and none do so yet.
    pub(super) fn can_auto_trash_startup_failure(&self, session: &Session) -> bool {
        !self.is_actor_session(&session.meta.id) && session.can_auto_trash_startup_failure()
    }

    pub(super) fn restored_startup_history(
        &self,
        meta: &SessionMeta,
        log: &[Envelope],
        event_count: u64,
        reached_start: bool,
        next_seq: u64,
    ) -> bool {
        let rows: Vec<_> = log
            .iter()
            .map(|entry| (entry.seq, evidence(&entry.event)))
            .collect();
        startup::restored_unused(startup::Restored {
            status: rule_status(meta.status),
            rows: &rows,
            complete: reached_start && event_count == log.len() as u64,
            next_seq,
            checkpoint: self
                .setting(&checkpoint_key(&meta.id))
                .and_then(|value| value.as_u64()),
        })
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
        let next_seq = session.next_seq;
        self.settle_startup(session, Command::Checkpoint { next_seq });
    }

    /// Decide against the settings under their lock, then store what changed.
    fn settle_startup(&self, session: &Session, command: Command) -> bool {
        let mut settings = self.inner.settings.lock();
        let outcome = decide(&state(session, &settings), command);
        let Some(event) = outcome.events.first() else {
            return false;
        };
        let (key, value) = match event {
            startup::Event::WorkBegan => return true,
            startup::Event::CheckpointMoved => (
                checkpoint_key(&session.meta.id),
                serde_json::to_value(outcome.state.checkpoint),
            ),
            startup::Event::CleanupChanged => (
                cleanup_key(&session.meta.id),
                serde_json::to_value(outcome.state.cleanup),
            ),
        };
        let value = value.expect("startup rule state serializes");
        settings.insert(key.clone(), value.clone());
        if let Some(tx) = &self.inner.store_tx {
            let _ = tx.send(StoreWrite::PutSetting { key, value });
        }
        true
    }
}

/// A candidate for the existing reversible Trash transaction.
pub struct StartupFailureCleanup {
    pub has_prompt: bool,
    pub session_id: String,
    pub parent_id: String,
    pub owner_user_id: Option<String>,
    pub next_seq: u64,
    pub notice_cmid: Option<String>,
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
            || !self.can_auto_trash_startup_failure(session)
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
        if new.meta.parent_session_id.as_deref() != Some(parent)
            || new.meta.trashed_at_ms.is_some()
            || new.meta.closing
            || !sessions
                .get(parent)
                .is_some_and(|p| p.meta.owner_user_id == new.meta.owner_user_id)
        {
            return false;
        }
        let replacement = new.attempt();
        let mut armed = false;
        for session in sessions.values() {
            if replacement.supersedes(&session.attempt())
                && self.can_auto_trash_startup_failure(session)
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
        self.settle_startup(
            session,
            Command::ArmCleanup {
                parent: parent.to_owned(),
                next_seq: session.next_seq,
                notice_cmid: notice_cmid.map(str::to_owned),
            },
        )
    }

    /// An explicit Restore wins over the old failure notice and superseding
    /// attempt. Persist the tombstone before restoring the Trash row, even if
    /// a late watch recovery would try to arm the same failure again.
    pub(super) fn suppress_restored_startup_cleanup(&self, session: &Session) {
        if !session.startup_failed() {
            return;
        }
        let parent = session.meta.parent_session_id.clone();
        self.settle_startup(
            session,
            Command::KeepRestored {
                parent: parent.expect("startup-failed child"),
                next_seq: session.next_seq,
            },
        );
    }

    pub(super) fn startup_cleanup_is_current(&self, session: &Session, next_seq: u64) -> bool {
        cleanup_intent(&self.inner.settings.lock(), &session.meta.id).is_some_and(|intent| {
            intent.covers(session.meta.parent_session_id.as_deref(), next_seq)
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
                if !self.can_auto_trash_startup_failure(session)
                    || parent.is_some_and(|parent| {
                        session.meta.parent_session_id.as_deref() != Some(parent)
                    })
                {
                    return None;
                }
                let intent = cleanup_intent(&settings, &session.meta.id)?;
                if !intent.covers(session.meta.parent_session_id.as_deref(), session.next_seq)
                    || !sessions
                        .get(&intent.parent)
                        .is_some_and(|p| p.meta.owner_user_id == session.meta.owner_user_id)
                {
                    return None;
                }
                Some(StartupFailureCleanup {
                    has_prompt: self.has_startup_prompt(session),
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
        let trashed = session.meta.trashed_at_ms.is_some();
        let creation = is_creation_prompt(&session.meta.id, Some(cmid));
        // Peer progress asks this for every queued prompt it watches.
        if !(session.startup_history_only && creation) {
            return false;
        }
        // A kept first prompt must still report its failed launch to the
        // original watch. Never mark the live session itself as trashed.
        if !trashed {
            return session.startup_failed()
                && self.startup_cleanup_is_current(session, session.next_seq);
        }
        let state = state(session, &self.inner.settings.lock());
        startup::retired_prompt(&state, trashed, creation)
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
        (echoed || session.reached_start || self.has_in_queue(session, |queued| queued == cmid))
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
    fn a_failed_start_keeps_the_first_prompt_after_its_queue_moves() {
        let hub = Hub::new();
        add(&hub, "parent", None, 0);
        add(&hub, "child", Some("parent"), 1);
        fail(&hub, "child");
        add(&hub, "replacement", Some("parent"), 2);
        assert!(hub.note_superseded_startup_failures("parent", "replacement"));
        let candidate = hub.startup_failure_cleanup_candidates(None).remove(0);
        assert!(!candidate.has_prompt);
        let view = crate::core::ActorView {
            queue: vec![Some("first".into())],
            ..Default::default()
        };
        // The idle shell was eligible just before its actor took the queue.
        for shown in [Some(view), None] {
            hub.show_actor("child", shown);
            assert!(hub.has_startup_prompt(&hub.inner.sessions.lock()["child"]));
            assert!(hub.startup_failure_cleanup_candidates(None).is_empty());
            let actor = crate::session_folders::FolderActor::local();
            assert!(
                hub.reserve_startup_failure_trash(&actor, "child", candidate.next_seq, 100)
                    .is_err()
            );
            assert!(!hub.session_is_trashed("child"));
        }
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
