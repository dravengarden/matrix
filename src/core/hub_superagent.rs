//! A non-reviving, non-queueing supervision delivery. An uncertain dispatch is
//! never retried automatically; the Controller ledger preserves its reservation.
use super::*;

impl DispatchOwnership {
    pub(super) fn supervised(
        hub: &Hub,
        session: &str,
        epoch: u64,
        supervision: Option<crate::superagent::DispatchContext>,
    ) -> Arc<Self> {
        Arc::new(Self {
            hub: Arc::downgrade(&hub.inner),
            session: session.into(),
            epoch,
            supervision,
        })
    }
    pub fn supervision(&self) -> Option<&crate::superagent::DispatchContext> {
        self.supervision.as_ref()
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

impl Hub {
    pub(super) fn note_dispatched(s: &mut Session, cmid: Option<&str>) {
        let Some(cmid) = cmid.filter(|c| Self::tracks_delivery(c)) else {
            return;
        };
        flight::remember(&mut s.dispatched_cmids, cmid, s.in_flight_epoch);
    }

    pub fn abandon_superagent_prompt(&self, session_id: &str, cmid: &str) {
        let of = Of::Message(cmid, None);
        if self.end_actor_prompt(session_id, of, ActorPromptEnd::Dropped) {
            return;
        }
        {
            let mut sessions = self.inner.sessions.lock();
            if let Some(s) = sessions.get_mut(session_id) {
                hub_dispatch_origin::remove_pending_echo(s, cmid);
                if s.dispatched_cmids
                    .iter()
                    .any(|p| p.cmid == cmid && p.epoch == s.in_flight_epoch)
                {
                    s.in_flight = false;
                    s.dispatch_pending = None;
                }
            }
        }
        // Failed supervision never enters the durable user queue.
        self.try_drain(session_id);
    }

    pub fn superagent_dispatch_current(
        &self,
        context: &crate::superagent::DispatchContext,
        cmid: &str,
    ) -> bool {
        let sessions = self.inner.sessions.lock();
        [context.target(), context.peer()].iter().all(|id| {
            sessions.get(*id).is_some_and(|s| {
                let waits = self.waiting(s);
                s.meta.owner_user_id.as_deref() == Some(context.owner.as_str())
                    && !waits.paused
                    && !s.meta.closing
                    && !s.meta.system
                    && !s
                        .meta
                        .execution_binding
                        .as_ref()
                        .is_some_and(|b| b.managed().is_some())
                    && s.meta.trashed_at_ms.is_none()
                    && s.meta.attention.is_empty()
                    && waits.queued == 0
                    && matches!(s.meta.status, Status::Running | Status::Busy)
            })
        }) && sessions.get(context.target()).is_some_and(|s| {
            s.meta.status == Status::Running
                && s.dispatch_pending == Some(s.in_flight_epoch)
                && s.dispatched_cmids
                    .iter()
                    .any(|p| p.cmid == cmid && p.epoch == s.in_flight_epoch)
        })
    }
    #[must_use]
    pub fn session_has_in_flight_prompt(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| self.waiting(s).in_flight)
    }

    /// Whether `session_id` has an active prompt, a pending dispatch, or queued
    /// prompt items waiting to run.
    #[must_use]
    pub fn session_has_pending_prompt_or_queue(&self, session_id: &str) -> bool {
        self.inner.sessions.lock().get(session_id).is_some_and(|s| {
            let waits = self.waiting(s);
            waits.in_flight || waits.leaving || waits.queued > 0
        })
    }

    /// Neither session of the pair is run by a call or an automation.
    fn superagent_may_use(&self, context: &crate::superagent::DispatchContext) -> bool {
        [context.target(), context.peer()]
            .iter()
            .all(|id| !self.is_managed_child(id) && !self.is_automation_run(id))
    }

    /// Whether the other session of the pair takes part, and both have one
    /// owner.
    fn superagent_peer_ready(
        &self,
        sessions: &HashMap<String, Session>,
        context: &crate::superagent::DispatchContext,
    ) -> bool {
        sessions.get(context.peer()).is_some_and(|p| {
            let waits = self.waiting(p);
            !waits.paused
                && !p.meta.closing
                && p.meta.trashed_at_ms.is_none()
                && matches!(p.meta.status, Status::Running | Status::Busy)
                && p.meta.attention.is_empty()
                && waits.queued == 0
                && p.meta.owner_user_id.as_deref() == Some(context.owner.as_str())
                && sessions
                    .get(context.target())
                    .is_some_and(|target| target.meta.owner_user_id == p.meta.owner_user_id)
        })
    }

    /// What the target's actor cannot see itself about a supervised prompt.
    #[must_use]
    pub fn superagent_pair_ready(&self, context: &crate::superagent::DispatchContext) -> bool {
        if !self.superagent_may_use(context) {
            return false;
        }
        let sessions = self.inner.sessions.lock();
        let system = sessions.get(context.target()).is_none_or(|s| s.meta.system);
        !system && self.superagent_peer_ready(&sessions, context)
    }

    /// No user queue item is overtaken and Pause/Stop cannot be overridden.
    /// The caller serializes policy admission and commits a receipt first.
    pub fn dispatch_superagent_once(
        &self,
        session_id: &str,
        text: String,
        cmid: String,
        context: crate::superagent::DispatchContext,
    ) -> bool {
        // An actor sends its prompts itself, these too.
        if !self.superagent_may_use(&context) || self.is_actor_session(session_id) {
            return false;
        }
        let dispatch = self.inner.dispatch_tx.lock();
        let Some(tx) = dispatch.as_ref() else {
            return false;
        };
        let Ok(permit) = tx.try_reserve() else {
            return false;
        };
        let req = {
            let mut sessions = self.inner.sessions.lock();
            if context.target() != session_id || !self.superagent_peer_ready(&sessions, &context) {
                return false;
            }
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            if s.meta.paused
                || s.meta.system
                || s.meta.closing
                || s.meta.trashed_at_ms.is_some()
                || !s.queue.is_empty()
                || !Self::ready(s, false)
                || !self.context_allows_dispatch(session_id, Some(&cmid))
                || Self::prompt_already_accepted(s, &cmid)
            {
                return false;
            }
            Self::settle_flight(s, flight::Command::Dispatch);
            let origin = crate::prompt_origin::DeliveryOrigin::cowboy("superagent");
            Self::note_dispatched(s, Some(&cmid));
            DispatchReq {
                ownership: DispatchOwnership::supervised(
                    self,
                    session_id,
                    s.in_flight_epoch,
                    Some(context),
                ),
                session_id: session_id.to_owned(),
                text,
                content: vec![],
                cmid: Some(cmid),
                explicit: false,
                origin: Some(origin.clone()),
                initiator: Some(origin.clone()),
                dispatch_origin: origin.clone(),
                trigger: origin,
            }
        };
        permit.send(req);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Hub {
        let hub = Hub::new();
        hub.create_local_session(
            "worker".into(),
            "codex".into(),
            "/tmp".into(),
            "worker".into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status("worker", Status::Running, None);
        hub.inner
            .sessions
            .lock()
            .get_mut("worker")
            .unwrap()
            .meta
            .owner_user_id = Some("owner".into());
        hub
    }

    fn context() -> crate::superagent::DispatchContext {
        crate::superagent::DispatchContext {
            owner: "owner".into(),
            coordinator: "worker".into(),
            worker: "worker".into(),
            revision: 1,
            evidence: "fixture".into(),
            follow_up: false,
        }
    }

    #[tokio::test]
    async fn superagent_cannot_dispatch_to_a_managed_child() {
        let hub = fixture();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        hub.set_dispatch_tx(tx);
        let binding = crate::execution_environment::ManagedChildV1 {
            schema: 1,
            phase: "managed_child".into(),
            session_id: "worker".into(),
            parent_session_id: "parent".into(),
            machine_id: "hawk".into(),
            workspace_id: "project".into(),
            cwd: "/owned/child".into(),
            profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
        };
        hub.inner
            .sessions
            .lock()
            .get_mut("worker")
            .unwrap()
            .meta
            .execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
            serde_json::to_value(binding).unwrap(),
        ));
        assert!(hub.is_managed_child("worker"));
        assert!(!hub.dispatch_superagent_once(
            "worker",
            "follow".into(),
            "cowboy-superagent:child".into(),
            context()
        ));
        assert!(rx.try_recv().is_err());
        assert!(!hub.session_has_in_flight_prompt("worker"));
    }

    #[tokio::test]
    async fn superagent_never_queues_revives_or_overtakes_a_user_prompt() {
        for held in [
            "paused", "exited", "crashed", "trashed", "closing", "queued", "hold",
        ] {
            let hub = fixture();
            let (tx, mut rx) = tokio::sync::mpsc::channel(1);
            hub.set_dispatch_tx(tx);
            {
                let mut sessions = hub.inner.sessions.lock();
                let s = sessions.get_mut("worker").unwrap();
                match held {
                    "paused" => s.meta.paused = true,
                    "exited" => s.meta.status = Status::Exited,
                    "crashed" => s.meta.status = Status::Crashed,
                    "trashed" => s.meta.trashed_at_ms = Some(1),
                    "closing" => s.meta.closing = true,
                    "queued" => s.queue.push(QueuedMessage {
                        id: "human".into(),
                        text: "wait".into(),
                        content: vec![],
                        cmid: None,
                        schedule: None,
                        origin: Some(crate::prompt_origin::DeliveryOrigin::Owner),
                        initiator: Some(crate::prompt_origin::DeliveryOrigin::Owner),
                        explicit: None,
                    }),
                    "hold" => s.delivery_hold = Some("interruption".into()),
                    _ => unreachable!(),
                }
            }
            assert!(
                !hub.dispatch_superagent_once(
                    "worker",
                    "follow".into(),
                    "cowboy-superagent:one".into(),
                    context()
                ),
                "{held}"
            );
            assert!(rx.try_recv().is_err());
            assert_eq!(
                hub.session_info("worker").unwrap().queue_count,
                usize::from(held == "queued")
            );
        }
    }

    #[tokio::test]
    async fn superagent_final_handoff_rechecks_pause_and_late_failure_keeps_newer_work() {
        let hub = fixture();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        hub.set_dispatch_tx(tx);
        let cmid = "cowboy-superagent:held";
        assert!(hub.dispatch_superagent_once("worker", "follow".into(), cmid.into(), context()));
        let _req = rx.recv().await.unwrap();
        assert!(hub.superagent_dispatch_current(&context(), cmid));
        hub.set_paused("worker", true);
        assert!(!hub.superagent_dispatch_current(&context(), cmid));
        hub.set_paused("worker", false);
        {
            let mut sessions = hub.inner.sessions.lock();
            let session = sessions.get_mut("worker").unwrap();
            session.in_flight_epoch += 1;
            session.in_flight = true;
            session.dispatch_pending = Some(session.in_flight_epoch);
        }
        hub.requeue_prompt(
            "worker",
            "late failure".into(),
            vec![],
            Some(cmid.into()),
            None,
            None,
        );
        assert!(hub.session_has_in_flight_prompt("worker"));
        assert_eq!(hub.session_info("worker").unwrap().queue_count, 0);
        assert!(!hub.superagent_dispatch_current(&context(), cmid));
    }

    #[tokio::test]
    async fn superagent_dispatch_has_no_human_origin_and_is_never_replayed() {
        let hub = fixture();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        hub.set_dispatch_tx(tx);
        let cmid = "cowboy-superagent:reserved-operation";
        assert!(hub.dispatch_superagent_once("worker", "follow".into(), cmid.into(), context()));
        let req = rx.recv().await.unwrap();
        assert!(!req.explicit);
        assert!(!crate::prompt_origin::origin_from_cmid(req.cmid.as_deref()).is_human());
        hub.record_prompt_dispatch(
            "worker",
            cmid.into(),
            req.dispatch_origin.clone(),
            req.trigger.clone(),
            1,
        );
        hub.push_tagged(
            "worker",
            Event::Update {
                update: serde_json::json!({
                    "sessionUpdate":"user_message_chunk","content":{"type":"text","text":"follow"},
                    "promptOrigin":{"actor":"human","source":"composer"}
                }),
            },
            Some(cmid.into()),
        );
        let (log, _) = hub.snapshot("worker").unwrap();
        let Event::Update { update } = &log.last().unwrap().event else {
            panic!("missing echo");
        };
        assert_eq!(update["promptOrigin"]["source"], "superagent");
        assert!(!crate::prompt_origin::is_human_prompt_update(update));
        assert!(!hub.dispatch_superagent_once("worker", "follow".into(), cmid.into(), context()));
        hub.requeue_prompt(
            "worker",
            "must not retry".into(),
            vec![],
            Some(cmid.into()),
            None,
            None,
        );
        assert!(!hub.session_has_in_flight_prompt("worker"));
        assert_eq!(hub.session_info("worker").unwrap().queue_count, 0);
    }
}
