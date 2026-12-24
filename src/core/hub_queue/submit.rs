//! Ordinary and automated prompt admission, including queue deduplication.
use super::*;
use crate::core::hub_managed_calls::PendingSave;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutomationDispatchToken {
    pub run_id: String,
    pub turn_id: String,
    pub command_id: String,
    pub content_digest: String,
}

static AUTOMATION_DISPATCH_TOKENS: std::sync::LazyLock<
    parking_lot::Mutex<std::collections::HashMap<String, AutomationDispatchToken>>,
> = std::sync::LazyLock::new(Default::default);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptAdmission {
    Accepted { interrupt: bool },
    Duplicate,
    Rejected,
}

impl PromptAdmission {
    pub fn admitted(self) -> bool {
        !matches!(self, Self::Rejected)
    }
}

impl Hub {
    /// Queue-aware send: dispatch immediately when the session is idle and
    /// nothing is queued/in-flight; otherwise append to the queue. The single
    /// entry point the Web composer uses (the bridge/API still use `Prompt`).
    pub fn submit(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> PromptAdmission {
        if self.reject_reserved_notice_cmid(session_id, cmid.as_deref()) {
            return PromptAdmission::Rejected;
        }
        let origin = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let admission = self.submit_inner(
            session_id,
            text,
            content,
            cmid,
            false,
            false,
            Some(origin.clone()),
            origin,
            None,
        );
        if matches!(admission, PromptAdmission::Accepted { .. }) {
            self.promote_trigger_if_person(session_id, caller);
        }
        admission
    }

    pub fn submit_context(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: String,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> PromptAdmission {
        let origin = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let admitted = self.submit_inner(
            session_id,
            text,
            content,
            Some(cmid),
            false,
            true,
            Some(origin.clone()),
            origin,
            None,
        );
        if matches!(admitted, PromptAdmission::Accepted { .. }) {
            self.drain_head(session_id, true, false, Some(caller));
        }
        admitted
    }

    #[must_use]
    pub fn force_submit(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        interrupt_on_busy: bool,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> bool {
        self.force_submit_once(session_id, text, content, cmid, interrupt_on_busy, caller)
            .unwrap_or(false)
    }

    /// `None` means no new admission: callers must not cancel or drain on replay.
    pub fn force_submit_once(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        interrupt_on_busy: bool,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> Option<bool> {
        match self.force_submit_admission(
            session_id,
            text,
            content,
            cmid,
            interrupt_on_busy,
            caller,
        ) {
            PromptAdmission::Accepted { interrupt } => Some(interrupt),
            _ => None,
        }
    }

    pub fn force_submit_admission(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        interrupt_on_busy: bool,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> PromptAdmission {
        let origin = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        self.force_submit_with_provenance(
            session_id,
            text,
            content,
            cmid,
            interrupt_on_busy,
            Some(origin.clone()),
            origin,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::core) fn force_submit_with_provenance(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        interrupt_on_busy: bool,
        content_origin: Option<crate::prompt_origin::DeliveryOrigin>,
        initiator: crate::prompt_origin::DeliveryOrigin,
    ) -> PromptAdmission {
        if self.refuses_actor(session_id, cmid.as_deref()) {
            return PromptAdmission::Rejected;
        }
        if self.is_managed_child(session_id)
            || self.is_automation_run(session_id)
            || self.reject_reserved_notice_cmid(session_id, cmid.as_deref())
        {
            return PromptAdmission::Rejected;
        }
        let dispatch_origin = crate::prompt_origin::compute_dispatch_origin(
            content_origin.as_ref(),
            Some(&initiator),
        );
        let owner_turn = dispatch_origin.is_owner();
        let wired = self.inner.dispatch_tx.lock().is_some();
        let mut dispatch = None;
        let mut interrupt = false;
        let duplicate;
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return PromptAdmission::Rejected;
            };
            if s.meta.closing || s.cold_tail.is_some() {
                tracing::error!(session_id, "forced prompt requires resident admission");
                return PromptAdmission::Rejected;
            }
            if self.reject_reserved_trash_mutation(s, cmid.as_deref()) {
                return PromptAdmission::Rejected;
            }
            let context_allows = self.context_allows_dispatch(session_id, cmid.as_deref());
            duplicate = cmid
                .as_deref()
                .filter(|c| Self::prompt_already_accepted(s, c))
                .map(str::to_owned);
            let row = QueuedMessage {
                id: self.next_qid(),
                text,
                content,
                cmid,
                schedule: None,
                origin: content_origin,
                initiator: Some(initiator.clone()),
                explicit: None,
            };
            if duplicate.is_some() {
                // fall through to the addressed confirmation below
            } else if Self::placement(s, wired, true, true, false, || context_allows)
                == queue::Placement::Direct
            {
                dispatch = Some(self.begin_direct_dispatch(session_id, s, row, true, initiator));
                self.save_pending_locked(session_id, s, PendingSave::default());
            } else {
                s.queue.insert(0, row);
                self.save_pending_locked(session_id, s, PendingSave::default());
                interrupt = interrupt_on_busy && context_allows;
            }
        }
        if let Some(cmid) = duplicate {
            self.confirm_delivered(session_id, &cmid);
            return PromptAdmission::Duplicate;
        }
        if owner_turn {
            self.notify_human_turn(session_id);
        }
        match dispatch {
            Some(req) => self.send_dispatch(req),
            None => self.publish_pending_snapshot(session_id, &[]),
        }
        PromptAdmission::Accepted { interrupt }
    }

    /// True when `session_id` carries a parentless `automation_run` binding
    /// (`docs/automations.md` §4.4). Ordinary ingress paths must fail closed.
    #[must_use]
    pub fn is_automation_run(&self, session_id: &str) -> bool {
        self.inner.sessions.lock().get(session_id).is_some_and(|s| {
            s.meta
                .execution_binding
                .as_ref()
                .is_some_and(|binding| binding.automation_run().is_some())
        })
    }

    /// Register a single-use automation prompt dispatch token bound to exact
    /// `(session_id, run_id, turn_id, command_id, content_digest)`.
    pub fn register_automation_dispatch_token(
        &self,
        session_id: &str,
        token: AutomationDispatchToken,
    ) {
        AUTOMATION_DISPATCH_TOKENS
            .lock()
            .insert(session_id.to_owned(), token);
    }

    /// Atomically validate and consume the single-use automation dispatch token
    /// at the shared supervisor delivery boundary.
    #[must_use]
    pub fn consume_automation_dispatch_token(
        &self,
        session_id: &str,
        command_id: &str,
        content_digest: &str,
    ) -> bool {
        let mut guard = AUTOMATION_DISPATCH_TOKENS.lock();
        let matches = guard.get(session_id).is_some_and(|tok| {
            tok.command_id == command_id && tok.content_digest == content_digest
        });
        if matches {
            guard.remove(session_id);
        }
        matches
    }

    /// Clear any unconsumed dispatch token if launch fails before send.
    pub fn clear_automation_dispatch_token(&self, session_id: &str) {
        AUTOMATION_DISPATCH_TOKENS.lock().remove(session_id);
    }

    /// Enforce single-use dispatch-token authorization at the supervisor prompt
    /// delivery boundary for `automation_run` sessions.
    pub fn authorize_automation_prompt(
        &self,
        session_id: &str,
        command: &crate::acp::AgentCommand,
    ) -> Result<(), String> {
        let crate::acp::AgentCommand::Prompt(blocks, cmid, _) = command else {
            return Ok(());
        };
        if !self.is_automation_run(session_id) {
            return Ok(());
        }
        let content_bytes = serde_json::to_vec(blocks).unwrap_or_default();
        let digest = crate::automations::sha256_prefixed(&content_bytes);
        if cmid
            .as_deref()
            .is_some_and(|id| self.consume_automation_dispatch_token(session_id, id, &digest))
        {
            Ok(())
        } else {
            Err("this session is controlled by a Cowboy Automation run; prompt requires a valid single-use dispatch token".into())
        }
    }

    /// Where a new prompt goes: straight to the worker, or into the queue.
    pub(in crate::core) fn placement(
        s: &Session,
        wired: bool,
        front: bool,
        forced: bool,
        passes_notices: bool,
        context_allows: impl FnOnce() -> bool,
    ) -> queue::Placement {
        let mut facts = Self::queue_facts(s);
        facts.empty |= passes_notices && Self::only_unasked_rows(s);
        let admission = queue::Admission {
            wired,
            front,
            forced,
        };
        queue::place(Self::gate(s), facts, admission, context_allows)
    }

    /// Refuse an ordinary prompt for a conversation another controller owns:
    /// a managed child's parent call, or an Automation run until handoff.
    fn refuse_controlled_session(&self, session_id: &str) -> bool {
        let reason = if self.is_managed_child(session_id) {
            "This child conversation is controlled by its parent's managed call"
        } else if self.is_automation_run(session_id) {
            "This session is controlled by a Cowboy Automation run"
        } else {
            return false;
        };
        self.broadcast_error(Some(session_id.to_owned()), reason.to_owned());
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::core) fn submit_inner(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        managed: bool,
        front: bool,
        content_origin: Option<crate::prompt_origin::DeliveryOrigin>,
        initiator: crate::prompt_origin::DeliveryOrigin,
        wakeup: Option<hub_wakeup::FiredWakeup>,
    ) -> PromptAdmission {
        if self.refuses_actor(session_id, cmid.as_deref())
            || !managed && self.refuse_controlled_session(session_id)
        {
            return PromptAdmission::Rejected;
        }

        let dispatch_origin = crate::prompt_origin::compute_dispatch_origin(
            content_origin.as_ref(),
            Some(&initiator),
        );
        // Only a verified owner submit resets the scheduler's runaway guard;
        // automation, delegated agents, legacy rows, and internal notices stay
        // in the unattended streak.
        let owner_turn = dispatch_origin.is_owner();
        let wired = self.inner.dispatch_tx.lock().is_some();
        let mut dispatch = None;
        let mut tell_hold = false;
        let duplicate;
        let notice_cmid = cmid
            .as_ref()
            .filter(|id| crate::agent_model::is_runtime_ledger_notice_cmid(id))
            .cloned();
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return PromptAdmission::Rejected;
            };
            if s.meta.closing || s.cold_tail.is_some() {
                tracing::error!(session_id, "prompt ingress requires resident admission");
                return PromptAdmission::Rejected;
            }
            if !matches!(
                &initiator,
                crate::prompt_origin::DeliveryOrigin::Cowboy { .. }
            ) && self.reject_reserved_trash_mutation(s, cmid.as_deref())
            {
                return PromptAdmission::Rejected;
            }
            if wakeup.is_some_and(|fired| !fired.is_current(s)) {
                return PromptAdmission::Rejected;
            }
            // Idempotent on cmid: a retry whose original landed in the queue, was
            // handed to a worker, or already echoed into the transcript must not
            // run again. The reconnecting client resends every unconfirmed submit.
            duplicate = cmid
                .as_deref()
                .filter(|c| {
                    Self::prompt_already_accepted(s, c)
                        || (wakeup.is_some() && self.wakeup_already_dispatched(session_id, s, c))
                })
                .map(str::to_owned);
            let row = QueuedMessage {
                id: self.next_qid(),
                text,
                content,
                cmid,
                schedule: None,
                origin: content_origin,
                initiator: Some(initiator.clone()),
                explicit: None,
            };
            let passes = self.passes_notices(s, &dispatch_origin);
            let mut placed = Self::placement(s, wired, front, false, passes, || {
                duplicate.is_none() && self.context_allows_dispatch(session_id, row.cmid.as_deref())
            });
            let leaves = placed == queue::Placement::Direct;
            if !managed
                && duplicate.is_none()
                && let Start::Waits { tell } = self.start_unasked(s, row.cmid.as_deref(), leaves)
            {
                if wakeup.is_some() {
                    drop(sessions);
                    self.tell_automatic_hold(session_id, tell);
                    return PromptAdmission::Rejected;
                }
                tell_hold = tell;
                placed = queue::Placement::Back;
            }
            let save = PendingSave {
                consumed_wakeup: wakeup.map(|fired| fired.fire_at_ms),
                ..PendingSave::default()
            };
            if duplicate.is_some() {
                // fall through to the addressed confirmation below
            } else if placed == queue::Placement::Direct {
                // Never an owner send (account gates); a prompt Cowboy
                // submitted by itself (a wakeup, a notice) is no user
                // request either and never gains a Pause bypass.
                let explicit = !managed
                    && !matches!(
                        initiator,
                        crate::prompt_origin::DeliveryOrigin::Cowboy { .. }
                    );
                dispatch =
                    Some(self.begin_direct_dispatch(session_id, s, row, explicit, initiator));
                if managed {
                    // The call's own ledger keeps this prompt and submits it
                    // again after a restart; a queued copy would compete.
                    s.durable_handoff_head = None;
                }
                if s.durable_handoff_head.is_some() {
                    self.save_pending_locked(session_id, s, save);
                }
            } else {
                Self::queue_row(s, row, front, passes);
                self.save_pending_locked(session_id, s, save);
            }
            if duplicate.is_none() && wakeup.is_some() {
                s.committed_wakeup = None;
            }
        }
        crate::logs::wait_cache::record_notice_admission(
            session_id,
            notice_cmid.as_deref(),
            if duplicate.is_some() {
                "duplicate"
            } else if dispatch.is_some() {
                "dispatch_pending"
            } else {
                "enqueued"
            },
        );
        if let Some(cmid) = duplicate {
            self.confirm_delivered(session_id, &cmid);
            return PromptAdmission::Duplicate;
        }
        if owner_turn {
            self.notify_human_turn(session_id);
        }
        match dispatch {
            // Dispatched straight through — never touched a list, so no flicker
            // of the prompt appearing-then-leaving the queue.
            Some(req) => self.send_dispatch(req),
            None => self.publish_pending_snapshot(session_id, &[]),
        }
        self.tell_automatic_hold(session_id, tell_hold);
        PromptAdmission::Accepted { interrupt: false }
    }

    /// Wake a cleanly dormant (`Exited`) parent whose queue head is a
    /// recovered completion notice. Checks `Exited` status and the exact
    /// completion ID while popping the queue head under the same lock so an
    /// interleaved removal or reorder can never wake the worker for another
    /// prompt.
    pub fn wake_queued_call_notice(&self, session_id: &str, completion_id: &str) -> bool {
        if self.refuses_actor(session_id, None) {
            return false;
        }
        if self.inner.dispatch_tx.lock().is_none() {
            return false;
        }
        let req = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            let leads = || {
                s.queue.first().is_some_and(|head| {
                    head.cmid.as_deref() == Some(completion_id)
                        && !self.is_row_withdrawing(session_id, &head.id)
                }) && !self.is_notice_withdrawing(session_id, completion_id)
                    && self.context_allows_dispatch(session_id, Some(completion_id))
            };
            let (gate, facts) = (Self::gate(s), Self::queue_facts(s));
            match queue::wakes_for_notice(gate, facts, s.meta.closing, leads) {
                queue::Wake::Now => {}
                queue::Wake::Later => {
                    s.handoff_fences.waiting_wake = Some(completion_id.to_owned());
                    return false;
                }
                queue::Wake::No => return false,
            }
            if let Start::Waits { tell } = self.start_unasked(s, Some(completion_id), true) {
                drop(sessions);
                self.tell_automatic_hold(session_id, tell);
                return false;
            }
            let mut head = s.queue.remove(0);
            let trigger = crate::prompt_origin::DeliveryOrigin::cowboy("managed_call");
            s.take_dispatch_intent(&mut head, completion_id, None);
            head.initiator.get_or_insert_with(|| trigger.clone());
            self.begin_direct_dispatch(session_id, s, head, false, trigger)
        };
        self.emit_pending(session_id);
        self.send_dispatch(req);
        true
    }

    /// Repeat the wake a Clear, a move or a fork held back, once none runs.
    /// Every such operation ends with a drain, which calls this.
    pub(super) fn wake_after_change(&self, session_id: &str) {
        let waiting = {
            let mut sessions = self.inner.sessions.lock();
            sessions
                .get_mut(session_id)
                .filter(|s| !Self::gate(s).changing())
                .and_then(|s| s.handoff_fences.waiting_wake.take())
        };
        if let Some(completion_id) = waiting {
            self.wake_queued_call_notice(session_id, &completion_id);
        }
    }

    /// Owner cancellation of a still-queued prompt by `cmid`. If the removed
    /// row was a completion notice, records `owner_withdrawn` atomically with
    /// the queue update so startup recovery does not replay it. A row being
    /// steered into the running turn stays: it may already be delivered.
    pub fn withdraw_queued_by_cmid(&self, session_id: &str, cmid: &str) -> bool {
        if self.refuses_actor(session_id, None) {
            return false;
        }
        let (removed, settled) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            let before = s.queue.len();
            let mut settled = Vec::new();
            let steered = &s.steer_reservations;
            s.queue.retain(|m| {
                if m.cmid.as_deref() == Some(cmid) && !steered.values().any(|r| r.row_id == m.id) {
                    if crate::agent_model::is_runtime_ledger_notice_cmid(cmid) {
                        settled.push((cmid.to_owned(), "owner_withdrawn".to_owned()));
                    }
                    false
                } else {
                    true
                }
            });
            (before != s.queue.len(), settled)
        };
        if removed {
            self.emit_pending_with_notice_ops(session_id, settled, Vec::new());
            self.try_drain(session_id);
        }
        removed
    }

    pub(in crate::core) fn reject_reserved_notice_cmid(
        &self,
        session_id: &str,
        cmid: Option<&str>,
    ) -> bool {
        if cmid.is_some_and(crate::agent_model::is_reserved_call_notice_cmid) {
            self.broadcast_error(
                Some(session_id.to_owned()),
                "reserved completion notice message id is not allowed for client submissions"
                    .to_owned(),
            );
            return true;
        }
        false
    }

    /// Whether `cmid` names a prompt a browser client minted. Hub-synthesized
    /// ids (scheduler wakeups, scheduled drafts, retry, legacy continuation)
    /// are deliberately reusable and never participate in delivery dedupe.
    /// A human/API prompt, not a scheduler, retry or managed-call prompt.
    pub fn is_authored_cmid(cmid: &str) -> bool {
        Self::is_client_cmid(cmid)
            && !cmid.starts_with(MANAGED_CALL_CMID_PREFIX)
            && !crate::agent_model::is_tracked_notice_cmid(cmid)
            && !cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX)
    }

    pub(in crate::core) fn is_client_cmid(cmid: &str) -> bool {
        !cmid.is_empty() && !cmid.starts_with("__") && !cmid.starts_with("cowboy-")
    }

    pub(in crate::core) fn tracks_delivery(cmid: &str) -> bool {
        Self::is_client_cmid(cmid) || cmid.starts_with("cowboy-superagent:")
    }

    /// True once this Hub has accepted the prompt: still queued, handed to a
    /// worker, or echoed into the transcript (which survives
    /// a Controller restart because the echo persists its `cmid`).
    pub(in crate::core) fn prompt_already_accepted(s: &Session, cmid: &str) -> bool {
        Self::prompt_already_accepted_excluding_draft(s, cmid, None)
    }

    pub(in crate::core) fn prompt_already_accepted_excluding_draft(
        s: &Session,
        cmid: &str,
        skip_draft_pos: Option<usize>,
    ) -> bool {
        if s.queue.iter().any(|m| m.cmid.as_deref() == Some(cmid))
            || s.drafts
                .iter()
                .enumerate()
                .any(|(i, m)| Some(i) != skip_draft_pos && m.cmid.as_deref() == Some(cmid))
        {
            return true;
        }
        s.reserved_recovery_cmids.contains(cmid)
            || s.in_flight_dispatch_cmids.contains(cmid)
            || (Self::tracks_delivery(cmid)
                && (s.dispatched_cmids.iter().any(|seen| seen.cmid == cmid)
                    || s.dispatched_origins.contains_key(cmid)
                    || s.committed_parked_cmids.iter().any(|c| c == cmid)
                    || s.log
                        .iter()
                        .rev()
                        .any(|entry| entry.cmid.as_deref() == Some(cmid))))
    }

    /// True when `cmid` is currently reserved by an in-flight durable recovery
    /// draft activation so competing steer/submit/dispatch paths cannot claim
    /// the same operation ID in SQL before the activation commits.
    pub fn is_cmid_reserved_for_recovery(&self, session_id: &str, cmid: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| s.reserved_recovery_cmids.contains(cmid))
    }

    /// True when `cmid` is already known in Hub's in-memory session state
    /// (queued, drafted, reserved, dispatched, parked, or in hot log).
    pub fn is_cmid_known_in_hub(&self, session_id: &str, cmid: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| Self::prompt_already_accepted(s, cmid))
    }

    /// Fold a durably retired `cmid` discovered on a Hub cache miss back into
    /// memory and send an addressed confirmation so the replaying browser drops
    /// its outbox entry without re-executing the retired prompt.
    pub fn confirm_durably_retired_cmid(&self, session_id: &str, cmid: &str) {
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            Self::note_dispatched(s, Some(cmid));
            if !s.committed_parked_cmids.iter().any(|c| c == cmid) {
                while s.committed_parked_cmids.len() >= 512 {
                    s.committed_parked_cmids.pop_front();
                }
                s.committed_parked_cmids.push_back(cmid.to_owned());
            }
            if let Some(rec) = s.dispatched_origins.get_mut(cmid) {
                rec.undelivered_retired = true;
            }
        }
        self.confirm_delivered(session_id, cmid);
    }

    /// Tell every client that `cmid` is already folded into this session, without
    /// changing or re-persisting the queue. Confirmations are monotonic facts the
    /// sync client accepts from any patch, so the resending device retires its
    /// outbox entry instead of waiting out an acknowledgement timeout.
    /// Capture `(queue, drafts, editing)` and assign the monotonic `queue:<sid>`
    /// sync version under one `sync -> sessions` lock acquisition (matching
    /// `sync_resync`'s lock order), so concurrent queue mutations and hold
    /// changes can never publish older rows under a newer version.
    pub(in crate::core) fn publish_pending_snapshot(
        &self,
        session_id: &str,
        extra_confirmed: &[String],
    ) {
        let state = format!("queue:{session_id}");
        let (version, value, confirmed) = {
            let mut reg = self.inner.sync.lock();
            let sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get(session_id) else {
                return;
            };
            let Some(shown) = self.shown_rows(s) else {
                return;
            };
            let (value, mut confirmed) = (shown.value, shown.confirmed);
            let entry = reg.entry(state.clone()).or_default();
            entry.version += 1;
            let version = entry.version;
            for cmid in extra_confirmed {
                if !confirmed.iter().any(|existing| existing == cmid) {
                    confirmed.push(cmid.clone());
                }
            }
            (version, value, confirmed)
        };
        tracing::info!(target: "cowboy::oplog", op = "change", %state, version, confirmed = ?confirmed);
        self.fanout(Outbound::SyncPatch {
            state,
            version,
            value,
            confirmed,
            resync: false,
        });
    }

    pub(in crate::core) fn confirm_delivered(&self, session_id: &str, cmid: &str) {
        if self.is_delivery_proven_in_hub(session_id, cmid) {
            self.confirm_proven_delivery(session_id, cmid);
        }
    }

    /// Confirm a `cmid` whose delivery the caller has proven, from this Hub or
    /// from the user echo in the stored transcript: the Hub's own evidence is
    /// bounded (hot log, recent dispatches) and partly lost on a restart.
    pub fn confirm_proven_delivery(&self, session_id: &str, cmid: &str) {
        self.publish_pending_snapshot(session_id, &[cmid.to_owned()]);
    }

    /// Whether this Hub still holds the evidence that `cmid` was delivered.
    /// `false` is not a denial: the stored transcript may hold its echo.
    pub fn is_delivery_proven_in_hub(&self, session_id: &str, cmid: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get(session_id) else {
            return false;
        };
        // Dispatch admission deduplicates execution but does not prove
        // delivery. Until a queue row or user echo owns the prompt, the
        // browser must retain its durable outbox (including attachments).
        s.committed_parked_cmids.iter().any(|c| c == cmid)
            || s.dispatched_origins
                .get(cmid)
                .is_some_and(|rec| rec.undelivered_retired)
            || s.queue
                .iter()
                .chain(&s.drafts)
                .any(|m| m.cmid.as_deref() == Some(cmid))
            || self.actor_queues(s, cmid)
            || self.actor_parks(s, cmid)
            || s.dispatched_cmids
                .iter()
                .any(|seen| seen.cmid == cmid && seen.echoed)
            || s.log
                .iter()
                .any(|entry| entry.cmid.as_deref() == Some(cmid) && is_user_message_chunk(entry))
    }
}

pub(super) fn extract_notice_settlements<'a>(
    items: impl IntoIterator<Item = &'a QueuedMessage>,
) -> Vec<(String, String)> {
    items
        .into_iter()
        .filter_map(|m| m.cmid.as_deref())
        .filter(|c| crate::agent_model::is_runtime_ledger_notice_cmid(c))
        .map(|c| (c.to_owned(), "owner_withdrawn".to_owned()))
        .collect()
}
