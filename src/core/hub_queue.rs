//! The Hub's per-session send queue and drafts: dispatch, draining, delivery holds, submission, queue and draft edits, and scheduled drafts.

use super::*;
use crate::matrix_session_rules::{queue, schedule};

mod automatic_restart;
use automatic_restart::Start;
pub use automatic_restart::{Asked, signed_in};
pub(in crate::core) use automatic_restart::{HELD_DETAIL, is_timer};
mod draft_transfers;
mod drain_metrics;
pub(in crate::core) use draft_transfers::LockedDrafts;
pub use draft_transfers::{DraftTransferReservation, PendingDraftTransferCommit};
mod drafts;
pub use drafts::{
    InFlightDispatchCmidGuard, PendingRecoveryActivationCommit, RecoveryActivationCommitStep,
    RecoveryActivationReservation, RecoveryReserveErr,
};
mod explicit_intent;
mod missed_timers;
mod refused_notices;
pub(in crate::core) use refused_notices::Refused;
mod retry;
pub use retry::Retry;
mod returned_cancels;
pub(in crate::core) use returned_cancels::LateCancel;
pub use returned_cancels::{PROMPT_CANCEL_UNCERTAIN, PROMPT_CANCELLED};
mod settled_pause;
pub use settled_pause::PAUSE_NEEDS_A_PERSON;
mod submit;
pub use submit::{AutomationDispatchToken, PromptAdmission};
mod turn_lifecycle;

pub(super) use explicit_intent::ExplicitIntent;
pub(in crate::core) use explicit_intent::{strip_displaced_intents, wait_serial};

/// The wait of a prompt the full dispatch channel returned.
const DISPATCH_FULL_WAIT: &str = super::wait_reason::DISPATCH_FULL;
pub use explicit_intent::{
    HELD_SEND_CLOCK_SKEW_MS, HELD_SEND_REPLAY_HORIZON_MS, HoldOutcome, MAX_HELD_COMMAND_BYTES,
    TARGET_RETRY_FIELD, TARGET_WAIT_REASON, next_wait, wait_awaits_target,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SteerSourceKind {
    Draft,
    Queued,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteerSource {
    pub kind: SteerSourceKind,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SteerReservation {
    pub kind: SteerSourceKind,
    pub row_id: String,
    pub text: String,
    pub content: Vec<serde_json::Value>,
}

impl Hub {
    pub(super) fn seed_restored_queue_ids(&self, sessions: &[RestoredSession]) {
        // Seed the qid counter PAST every restored id. The counter (`next_qid`)
        // is in-memory and resets to 1 on each daemon restart, so without this a
        // draft/queued message created after a restart reuses q1, q2, … and
        // collides with a pre-restart one — duplicate ids, which the client keys
        // rows by, so a "3 Drafts" header renders only 2 distinct rows. Done
        // before the loop so the dedup below can mint fresh ids past the max.
        let mut max_qid = 0u64;
        for r in sessions {
            for m in r.queue.iter().chain(r.drafts.iter()) {
                let raw = m.id.rsplit('-').next().unwrap_or(&m.id);
                if let Some(n) = raw.strip_prefix('q').and_then(|s| s.parse::<u64>().ok()) {
                    max_qid = max_qid.max(n);
                }
            }
        }
        self.inner.next_qid.store(max_qid + 1, Ordering::Relaxed);
    }

    pub(super) fn next_qid(&self) -> String {
        format!("q{}", self.inner.next_qid.fetch_add(1, Ordering::Relaxed))
    }

    pub(super) fn repaired_qid(&self, existing: &str) -> String {
        let mut kinds = ["recovery-notice-", "recovery-"].into_iter();
        let kind = kinds.find(|kind| existing.starts_with(kind));
        format!("{}{}", kind.unwrap_or_default(), self.next_qid())
    }

    /// Re-broadcast (and persist) a session's queue + drafts after any change.
    /// Re-locks `sessions`, so callers MUST NOT hold the lock when calling.
    pub(super) fn emit_pending(&self, session_id: &str) {
        self.emit_pending_with_notice_ops(session_id, Vec::new(), Vec::new());
    }

    pub(super) fn send_dispatch(&self, req: DispatchReq) {
        let Some(req) = self.wait_until_stored(req) else {
            return;
        };
        let rejected = {
            let tx = self.inner.dispatch_tx.lock();
            let Some(tx) = tx.as_ref() else {
                return;
            };
            tx.try_send(req).err()
        };
        // Rejection of an already-parked prompt can drain the next head.
        // Do not hold dispatch_tx across this callback.
        if let Some(error) = rejected {
            self.retain_rejected_dispatch(error.into_inner());
        }
    }

    /// A prompt the full dispatch channel refused goes back to the queue
    /// under a wait, so maintenance retries it once the channel drains: an
    /// idle session has no other event that would (a fired wakeup is gone
    /// from the scheduler). An explicit one keeps its intent.
    pub(super) fn retain_rejected_dispatch(&self, req: DispatchReq) {
        tracing::error!(session = %req.session_id, "dispatch queue rejected a prompt");
        self.set_resource_wait(&req.session_id, Some(DISPATCH_FULL_WAIT.to_owned()));
        self.edit_resource_wait(&req.session_id, |current| {
            Some(next_wait(current.as_ref(), DISPATCH_FULL_WAIT))
        });
        let session_id = req.session_id.clone();
        self.return_to_queue(req);
        self.broadcast_error(
            Some(session_id),
            "dispatch queue is full; prompt remains queued".to_owned(),
        );
    }

    /// A prompt that did not get to the dispatcher is a queued row again.
    pub(super) fn return_to_queue(&self, req: DispatchReq) {
        let expected_epoch = req.ownership.epoch();
        self.requeue_dispatch_inner(
            &req.session_id,
            req.text,
            req.content,
            req.cmid,
            req.origin,
            req.initiator,
            true,
            req.explicit,
            Some(expected_epoch),
            false,
        );
    }

    /// Whether a queued prompt can be dispatched now. `allow_revive` is the
    /// crucial distinction between the two callers:
    ///
    /// - **AUTO-drain** (turn-end / a queue mutation while idle) passes `false`,
    ///   so it ONLY fires into an alive, idle agent (`Running`). It must never
    ///   revive a dead one — otherwise an agent that exits or crashes MID-TASK
    ///   clears the in-flight guard on its death edge and the auto-drain would
    ///   immediately send the next queued prompt into a freshly-revived agent
    ///   that has lost the unfinished task. That is the "a task wasn't done but
    ///   the queue auto-sent" bug.
    /// - **EXPLICIT** sends (submit a new message, "send now") pass `true`,
    ///   deliberately reviving an exited/crashed session via `session/load`.
    ///
    /// Both require that nothing of ours is already in flight.
    pub fn delivery_hold(&self, session_id: &str) -> Option<String> {
        if self.is_actor_session(session_id) {
            return self.actor_view(session_id)?.delivery_hold;
        }
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .and_then(|s| s.delivery_hold.clone())
    }

    /// Caller must commit the corresponding setting first. This method only
    /// publishes already-durable state, never sends a second write-behind.
    pub fn publish_delivery_hold(&self, session_id: &str, operation: Option<String>) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            s.delivery_hold.clone_from(&operation);
        }
        self.load_settings(vec![(
            format!(
                "{}{session_id}",
                settings_keys::SESSION_DELIVERY_HOLD_PREFIX
            ),
            serde_json::json!(operation),
        )]);
        self.broadcast_session(session_id);
        if operation.is_none() {
            self.try_drain(session_id);
        }
    }

    /// Run exactly the replacement message after its original turn has ended.
    /// Other queued items and the user's Pause remain unchanged.
    pub fn dispatch_interrupt_once(
        &self,
        session_id: &str,
        operation: &str,
        text: String,
        content: Vec<serde_json::Value>,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> bool {
        if self.refuses_actor(session_id, Some(operation)) {
            return false;
        }
        if self.reject_reserved_notice_cmid(session_id, Some(operation))
            || self.inner.dispatch_tx.lock().is_none()
        {
            return false;
        }
        let origin = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let dispatch_origin =
            crate::prompt_origin::compute_dispatch_origin(Some(&origin), Some(&origin));
        let req = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            let gate = queue::Gate {
                fork_staging: self.native_fork_staging(session_id),
                ..Self::gate(s)
            };
            if s.pause_needs_person && !caller.is_person() {
                return false;
            }
            let owns = s.delivery_hold.as_deref() == Some(operation);
            if !queue::interrupts(gate, owns, || {
                self.context_allows_dispatch(session_id, Some(operation))
            }) {
                return false;
            }
            if Self::prompt_already_accepted(s, operation) {
                return true;
            }
            Self::settle_flight(s, flight::Command::Dispatch);
            Self::note_dispatched(s, Some(operation));
            DispatchReq {
                ownership: DispatchOwnership::new(self, session_id, s.in_flight_epoch),
                session_id: session_id.to_owned(),
                text,
                content,
                cmid: Some(operation.to_owned()),
                explicit: true,
                origin: Some(origin.clone()),
                initiator: Some(origin.clone()),
                dispatch_origin: dispatch_origin.clone(),
                trigger: origin,
            }
        };
        if dispatch_origin.is_owner() {
            self.notify_human_turn(session_id);
        }
        self.send_dispatch(req);
        true
    }

    /// Whether the Trash alone is why [`Self::dispatch_interrupt_once`] refused
    /// `operation`: nothing was sent, and nothing will be.
    pub fn trash_refuses_interrupt(&self, session_id: &str, operation: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| Self::gate(s).trashed && !Self::prompt_already_accepted(s, operation))
    }

    /// What stands between the session and its next prompt.
    pub(super) fn gate(s: &Session) -> queue::Gate {
        queue::Gate {
            status: rule_status(s.meta.status),
            free: !s.in_flight && s.dispatch_pending.is_none(),
            trashed: s.trash_pending || s.meta.trashed_at_ms.is_some(),
            delivery_hold: s.delivery_hold.is_some(),
            clearing: s.clear_pending,
            moving: s.handoff_fences.blocks_dispatch(),
            fork_staging: s.native_fork_staging,
            unread: s.history_unavailable,
        }
    }

    pub(super) fn ready(s: &Session, allow_revive: bool) -> bool {
        Self::gate(s).ready(allow_revive)
    }

    /// The queue as a drain or a new prompt finds it.
    pub(super) fn queue_facts(s: &Session) -> queue::Queue {
        let head = s.queue.first();
        let editing = match s.editing.as_deref() {
            None => queue::Editing::Nothing,
            Some(id) if s.drafts.iter().any(|m| m.id == id) => queue::Editing::Draft,
            Some(id) if head.is_some_and(|head| head.id == id) => queue::Editing::Head,
            Some(_) => queue::Editing::Row,
        };
        queue::Queue {
            paused: s.meta.paused,
            held: s.pause_needs_person,
            empty: head.is_none(),
            editing,
            awaits_target: s.explicit.awaits_target(),
            head_requested: s.explicit_head(),
        }
    }

    fn drain_decision(
        &self,
        session_id: &str,
        s: &Session,
        by: queue::Drain,
        revive: bool,
        person: bool,
    ) -> queue::Decision {
        self.head_decision(session_id, s, s.queue.first(), by, revive, person)
    }

    /// Whether `row` would go to a worker if it were first and asked for.
    fn leaves_if_asked(&self, session_id: &str, s: &Session, row: &QueuedMessage) -> bool {
        let asked = queue::Drain::Requested;
        self.head_decision(session_id, s, Some(row), asked, true, false)
            == queue::Decision::Dispatch
    }

    fn head_decision(
        &self,
        session_id: &str,
        s: &Session,
        head: Option<&QueuedMessage>,
        by: queue::Drain,
        revive: bool,
        person: bool,
    ) -> queue::Decision {
        let cmid = head.and_then(|head| head.cmid.as_deref());
        let mut facts = Self::queue_facts(s);
        facts.held &= !person;
        let asked = person && by.requested();
        if !asked && head.is_some_and(|head| s.for_person(head)) {
            return queue::Decision::AwaitsRetry;
        }
        queue::drain(
            Self::gate(s),
            facts,
            by,
            revive,
            || {
                !s.handoff_fences.holds_notice(cmid)
                    && self.context_allows_dispatch(session_id, cmid)
            },
            || {
                head.is_some_and(|head| {
                    self.is_row_withdrawing(session_id, &head.id)
                        || s.steer_reservations.values().any(|r| r.row_id == head.id)
                        || cmid.is_some_and(|cid| self.is_notice_withdrawing(session_id, cid))
                })
            },
        )
    }

    /// The drain policy for one session as the drain would evaluate it now.
    #[cfg(test)]
    pub(super) fn drain_decision_for(
        &self,
        session_id: &str,
        allow_revive: bool,
        manual: bool,
    ) -> Option<queue::Decision> {
        let by = if manual {
            queue::Drain::Requested
        } else {
            queue::Drain::Automatic
        };
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        Some(self.drain_decision(session_id, s, by, allow_revive, manual))
    }

    /// Dispatch the head of a session's queue if it can take a turn and the head
    /// isn't held for editing. Pops the head, marks in-flight, hands the prompt
    /// to the dispatcher task, and re-broadcasts the shrunken queue. No-op
    /// otherwise. `allow_revive` is forwarded to [`Self::ready`].
    pub(super) fn drain_head(
        &self,
        session_id: &str,
        allow_revive: bool,
        manual: bool,
        trigger: Option<&crate::prompt_origin::RequestCaller>,
    ) {
        self.drain_head_inner(session_id, allow_revive, manual, trigger, None, false, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn drain_head_inner(
        &self,
        session_id: &str,
        allow_revive: bool,
        manual: bool,
        trigger: Option<&crate::prompt_origin::RequestCaller>,
        expected_head_id: Option<&str>,
        retry: bool,
        command: Option<&str>,
    ) {
        // Nobody asked: every change of a status and every end of a turn comes here.
        if !manual && trigger.is_none() && self.actor_has_all_rows(session_id) {
            return;
        }
        if self.refuses_actor(session_id, None) {
            return;
        }
        if self.inner.dispatch_tx.lock().is_none() {
            return;
        }
        let req = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let by_person = trigger.is_some_and(crate::prompt_origin::RequestCaller::is_person);
            let asked = manual && by_person;
            let Some(passed) = self.pass_refused_notices(s, asked) else {
                return;
            };
            if let Some(expected) = expected_head_id
                && s.queue.first().is_none_or(|head| head.id != expected)
            {
                refused_notices::undo_pass(s, passed);
                return;
            }
            let by = match (manual, trigger, retry) {
                (true, Some(_), _) => queue::Drain::Requested,
                // A caller-less manual drain repeats a request that waited.
                (true, None, _) => queue::Drain::RepeatedRequest,
                (false, _, true) => queue::Drain::Retry,
                (false, _, false) => queue::Drain::Automatic,
            };
            let revive =
                allow_revive || (s.exit_flags.may_revive() && s.meta.status == Status::Exited);
            let head = s.queue.first();
            // A repeated request is still the one of whoever asked.
            let by_owner = match trigger {
                Some(caller) => caller.is_person(),
                None if manual => (head.and_then(|head| head.initiator.as_ref()))
                    .is_some_and(crate::prompt_origin::DeliveryOrigin::is_owner),
                None => false,
            };
            let decided = self.drain_decision(session_id, s, by, revive, by_owner);
            let unasked = !by.requested() && !by_owner;
            if decided != queue::Decision::Dispatch || unasked && self.waits_for_a_person(s) {
                refused_notices::undo_pass(s, passed);
                return;
            }
            let cmid = head.and_then(|head| head.cmid.as_deref());
            if !by_owner && let Start::Waits { tell } = self.start_unasked(s, cmid, true) {
                refused_notices::undo_pass(s, passed);
                drop(sessions);
                self.tell_automatic_hold(session_id, tell);
                if manual && trigger.is_some() {
                    self.tell_prompt_kept(session_id, command);
                }
                return;
            }
            let mut head = s.queue.remove(0);
            if asked && let Some(cmid) = head.cmid.as_deref() {
                self.asked_notice_leaves(session_id, cmid);
            }
            drain_metrics::record(session_id, &head, &s.queue);
            let effective_trigger = trigger
                .map(crate::prompt_origin::DeliveryOrigin::from_caller)
                .or_else(|| head.initiator.clone());
            let dispatch_origin = crate::prompt_origin::compute_dispatch_origin(
                head.origin.as_ref(),
                effective_trigger.as_ref(),
            );
            let record_trigger = effective_trigger
                .clone()
                .unwrap_or_else(|| crate::prompt_origin::DeliveryOrigin::cowboy("legacy_queue"));
            let dispatch_cmid = hub_dispatch_origin::ensure_dispatch_cmid(head.cmid.take());
            let handoff_row = QueuedMessage {
                id: head.id.clone(),
                text: head.text.clone(),
                content: head.content.clone(),
                cmid: Some(dispatch_cmid.clone()),
                schedule: head.schedule.clone(),
                origin: head.origin.clone(),
                initiator: effective_trigger.clone(),
                explicit: head.explicit.clone(),
            };
            let carried = s.take_dispatch_intent(&mut head, &dispatch_cmid, command);
            Self::settle_flight(s, flight::Command::Dispatch);
            s.durable_handoff_head = Some((s.in_flight_epoch, handoff_row));
            Self::note_dispatched(s, Some(&dispatch_cmid));
            DispatchReq {
                ownership: DispatchOwnership::new(self, session_id, s.in_flight_epoch),
                session_id: session_id.to_owned(),
                text: head.text,
                content: head.content,
                cmid: Some(dispatch_cmid),
                // A held row's intent travels with it, whichever retry took it.
                explicit: manual || carried,
                origin: head.origin,
                initiator: effective_trigger,
                dispatch_origin,
                trigger: record_trigger,
            }
        };
        if req.dispatch_origin.is_owner() {
            self.notify_human_turn(session_id);
        } else if trigger.is_some_and(crate::prompt_origin::RequestCaller::is_person) {
            self.lift_automatic_hold(session_id);
        }
        self.emit_pending(session_id);
        self.send_dispatch(req);
    }

    /// Dispatch `target_row_id` ONLY when it is currently at the queue head and
    /// ordinary non-manual drain rules (`!paused`, `editing.is_none()`, ready,
    /// context allows) permit dispatch. Used by committed recovery-draft
    /// activations so they never bypass Pause/Edit or drain an unrelated older
    /// queued prompt under the activating caller's trigger.
    pub(super) fn drain_specific_head(
        &self,
        session_id: &str,
        target_row_id: &str,
        allow_revive: bool,
        trigger: Option<&crate::prompt_origin::RequestCaller>,
    ) {
        self.drain_head_inner(
            session_id,
            allow_revive,
            false,
            trigger,
            Some(target_row_id),
            false,
            None,
        );
    }

    pub(super) fn try_drain(&self, session_id: &str) {
        self.drain_head(session_id, false, false, None);
        self.wake_after_change(session_id);
    }

    pub fn drain_now(&self, session_id: &str, caller: &crate::prompt_origin::RequestCaller) {
        self.drain_head(session_id, true, true, Some(caller));
    }

    pub fn retry_resource_wait(&self, session_id: &str) {
        self.drain_head(session_id, true, false, None);
    }

    /// Maintenance's retry of a waiting session whose execution Machine it
    /// found connected: the only automatic drain a target wait lets through.
    pub fn retry_connected_wait(&self, session_id: &str) {
        self.retry_connected_head(session_id, None);
    }

    /// A returned dispatch can revive a crashed session only while that
    /// same row remains at the front. Keep Pause and editing protections.
    pub fn retry_connected_head(&self, id: &str, row: Option<&str>) {
        self.drain_head_inner(id, true, false, None, row, true, None);
    }

    /// Retry a previously explicit send parked on a resource wait, preserving
    /// its stored `(origin, initiator)` without fabricating a new caller.
    /// Only the row that intent was recorded for is sent this way.
    pub fn retry_explicit_wait(&self, session_id: &str) {
        self.drain_head(session_id, true, true, None);
    }

    /// Whether the session's head is a held explicit send.
    pub fn explicit_wait(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(Session::explicit_head)
    }

    /// Clear the in-flight guard (used by the dispatcher when a send fails) and
    /// try the next queued prompt.
    pub fn clear_in_flight(&self, session_id: &str) {
        if self.end_actor_prompt(session_id, Of::Uncarried, ActorPromptEnd::Dropped) {
            return;
        }
        self.free_slot(session_id, flight::Owner::Current);
    }

    /// Drop a dispatch that must not run. The slot is freed only if this
    /// dispatch still holds it, never for the prompt that has it now.
    pub fn drop_dispatch(&self, dispatch: &DispatchOwnership) {
        let of = Of::Epoch(dispatch.epoch);
        if self.end_actor_prompt(&dispatch.session, of, ActorPromptEnd::Dropped) {
            return;
        }
        self.free_slot(&dispatch.session, flight::Owner::Epoch(dispatch.epoch));
    }

    fn free_slot(&self, session_id: &str, owner: flight::Owner) {
        let cleared_handoff = {
            let mut sessions = self.inner.sessions.lock();
            if let Some(s) = sessions.get_mut(session_id) {
                Self::settle_flight(s, flight::Command::Return { owner })
                    .is_some_and(|over| over.copy_expired)
            } else {
                false
            }
        };
        if cleared_handoff {
            self.emit_pending(session_id);
        }
        self.try_drain(session_id);
    }

    /// Put a dispatched-but-never-run prompt BACK on the queue front.
    ///
    /// A prompt sent to a session that had to REVIVE rides `cmd_rx` into the
    /// freshly-spawned agent thread. If that agent dies during cold-start (e.g.
    /// the `npx` adapter fails to install) it returns BEFORE the command loop
    /// consumes `cmd_rx`, so the prompt is never logged and — without this —
    /// evaporates with the dead thread: gone from the composer (cleared on send),
    /// the queue (it was dispatched straight through), the transcript (never
    /// echoed), and even Retry (which reads the log). `run_agent` salvages the
    /// un-consumed prompt here so it lands back in the durable queue — visible
    /// again, and re-drained the moment the session next reaches `Running`.
    /// Idempotent on `cmid` (a racing re-revive must not double-queue it).
    ///
    /// A head that is a held explicit send (another row's Send now, held
    /// while this prompt was out) stays first, as that send was promised; the
    /// prompt returns right behind it.
    pub fn requeue_prompt(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        origin: Option<crate::prompt_origin::DeliveryOrigin>,
        initiator: Option<crate::prompt_origin::DeliveryOrigin>,
    ) {
        self.requeue_dispatch_inner(
            session_id, text, content, cmid, origin, initiator, false, false, None, true,
        );
    }

    /// [`Self::requeue_prompt`] for a dispatch a transient condition returned:
    /// an `explicit` one keeps its intent (and a held Send now's command) on
    /// its row, in the same queue write, as long as it is back at the head.
    #[allow(clippy::too_many_arguments)]
    pub fn requeue_dispatch(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        origin: Option<crate::prompt_origin::DeliveryOrigin>,
        initiator: Option<crate::prompt_origin::DeliveryOrigin>,
        explicit: bool,
    ) {
        self.requeue_dispatch_inner(
            session_id, text, content, cmid, origin, initiator, true, explicit, None, true,
        );
    }

    /// Requeue a prompt while releasing `in_flight` / `dispatch_pending` ONLY if
    /// `expected_in_flight_epoch` still owns the session guard (R5-M7).
    #[allow(clippy::too_many_arguments)]
    pub fn requeue_prompt_for_epoch(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        origin: Option<crate::prompt_origin::DeliveryOrigin>,
        initiator: Option<crate::prompt_origin::DeliveryOrigin>,
        expected_in_flight_epoch: Option<u64>,
    ) {
        self.requeue_dispatch_inner(
            session_id,
            text,
            content,
            cmid,
            origin,
            initiator,
            false,
            false,
            expected_in_flight_epoch,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn requeue_dispatch_inner(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        origin: Option<crate::prompt_origin::DeliveryOrigin>,
        initiator: Option<crate::prompt_origin::DeliveryOrigin>,
        transient: bool,
        explicit: bool,
        expected_in_flight_epoch: Option<u64>,
        unconditional_clear: bool,
    ) {
        if let Some(id) = cmid.as_deref() {
            let of = Of::Message(id, expected_in_flight_epoch);
            let end = ActorPromptEnd::Returned {
                reason: "the prompt came back before it reached the agent".into(),
                keeps_request: explicit,
                passes: transient,
            };
            if self.end_actor_prompt(session_id, of, end) {
                return;
            }
        }
        if let Some(id) = cmid
            .as_deref()
            .filter(|id| id.starts_with("cowboy-superagent:"))
        {
            self.record_session_error(
                session_id,
                &format!("Super-agent delivery returned without replay: {id}"),
            );
            self.abandon_superagent_prompt(session_id, id);
            return;
        }
        // The actor keeps the prompt until it knows better, and nobody sends it
        // from there meanwhile. A copy here would be sent past it.
        if self.actor_has_rows(session_id) {
            tracing::error!(session_id, "a prompt came back that its actor did not send");
            return;
        }
        let released_claims: Vec<crate::store::NoticeClaimRelease> = cmid
            .as_deref()
            .filter(|id| crate::agent_model::is_runtime_ledger_notice_cmid(id))
            .and_then(|id| self.take_requeue_claim_release(session_id, id))
            .map(|(cid, stamp, cmd_id)| crate::store::NoticeClaimRelease {
                completion_id: cid,
                expected_stamp: Some(stamp),
                expected_command_id: Some(cmd_id.clone()),
                expected_worker_epoch: None,
                require_worker_epoch_match: false,
                receipt_key: format!("requeue:{cmd_id}"),
                reconcile_only: false,
            })
            .into_iter()
            .collect();
        let original = content.len();
        let content =
            crate::session_context::without_preamble(self, session_id, cmid.as_deref(), content);
        // Runtime returns join every text block; drop the preamble's line too.
        let text = if content.len() < original {
            content
                .iter()
                .filter_map(|value| value.get("text").and_then(serde_json::Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            text
        };
        let mut cancelled = false;
        let (inserted, released_parked) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            if let Some(cid) = cmid.as_deref().filter(|cid| {
                Self::recovery_park_known(s, &self.inner.notice_claims.lock(), session_id, cid)
            }) {
                // A late return of the original command must not enqueue it
                // after its client/runtime recovery draft has taken ownership.
                // Release only the returning dispatch's guard, not a newer turn.
                (
                    true,
                    Self::release_parked_dispatch(s, cid, expected_in_flight_epoch),
                )
            } else {
                if unconditional_clear {
                    // Direct caller owns the current dispatch attempt; release guard and
                    // drop any unhanded durable_handoff_head since the row is returning.
                    let owner = flight::Owner::Current;
                    Self::settle_flight(s, flight::Command::Return { owner });
                    if let Some(c) = cmid.as_deref() {
                        flight::forget(&mut s.dispatched_cmids, c, None);
                        hub_dispatch_origin::remove_pending_echo(s, c);
                    }
                } else {
                    Self::release_matching_in_flight_guard(
                        s,
                        cmid.as_deref(),
                        expected_in_flight_epoch,
                    );
                }
                cancelled = self.is_cancelled(session_id, cmid.as_deref());
                if cancelled {
                    s.queue.retain(|m| m.cmid != cmid);
                    (true, false)
                } else if let Some(index) = cmid
                    .as_deref()
                    .and_then(|c| s.queue.iter().position(|m| m.cmid.as_deref() == Some(c)))
                {
                    let held = s.explicit_head();
                    s.restore_dispatch_intent(index, cmid.as_deref(), explicit);
                    (held != s.explicit_head(), false)
                } else {
                    let index = queue::return_position(s.explicit_head());
                    let id = self.next_qid();
                    s.queue.insert(
                        index,
                        QueuedMessage {
                            id,
                            text,
                            content,
                            cmid: cmid.clone(),
                            schedule: None,
                            origin,
                            initiator,
                            explicit: None,
                        },
                    );
                    s.restore_dispatch_intent(index, cmid.as_deref(), explicit);
                    (true, false)
                }
            }
        };
        if inserted || !released_claims.is_empty() {
            self.emit_pending_with_notice_ops(session_id, Vec::new(), released_claims);
        }
        if cancelled {
            self.finish_cancel(session_id, cmid.as_deref());
        }
        if released_parked || cancelled {
            self.try_drain(session_id);
        }
    }

    /// Whether something in progress owns the row or the queue `edit` changes.
    /// Edits of all rows (`None`) skip steered rows themselves.
    fn refuses_edit(&self, s: &Session, edit: queue::Edit, row: Option<&str>) -> bool {
        let respects = edit.respects();
        (respects.trash && self.reject_reserved_trash_mutation(s, None))
            || (respects.returning && s.handoff_fences.cancel_pending)
            || (respects.steered
                && row.is_some_and(|id| s.steer_reservations.values().any(|r| r.row_id == id)))
    }

    /// Drop one queued prompt. Returns whether the row was still queued.
    pub fn remove_queued(&self, session_id: &str, id: &str) -> bool {
        if self.refuses_actor(session_id, None) {
            return false;
        }
        let (removed, settled, dropped_reservation) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            if self.refuses_edit(s, queue::Edit::Remove, Some(id)) {
                return false;
            }
            let settled = submit::extract_notice_settlements(s.queue.iter().filter(|m| m.id == id));
            let taken: Vec<_> = s.queue.extract_if(.., |m| m.id == id).collect();
            self.note_removed(session_id, &taken);
            let res_before = s.steer_reservations.len();
            s.steer_reservations.retain(|_, r| r.row_id != id);
            if s.editing.as_deref() == Some(id) {
                s.editing = None;
                s.editing_token = None;
            }
            (
                !taken.is_empty(),
                settled,
                res_before != s.steer_reservations.len(),
            )
        };
        if dropped_reservation {
            self.persist_steer_reservations(session_id);
        }
        self.emit_pending_with_notice_ops(session_id, settled, Vec::new());
        self.try_drain(session_id);
        removed
    }

    /// Remove exactly one still-queued prompt by its client correlation id.
    ///
    /// ACP `session/cancel` is session-scoped, but a bridge prompt can be
    /// waiting behind a turn started by another surface. Cancelling that
    /// request must not interrupt the unrelated active turn. Returns whether a
    /// queued prompt was removed; an already-dispatched prompt is absent and
    /// must instead be cancelled through the provider.
    pub fn remove_queued_by_cmid(&self, session_id: &str, cmid: &str) -> bool {
        if self.refuses_actor(session_id, None) {
            return false;
        }
        let removed = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            if self.refuses_edit(s, queue::Edit::Cancel, None) {
                return false;
            }
            let res = &s.steer_reservations;
            let taken = s.queue.extract_if(.., |m| {
                m.cmid.as_deref() == Some(cmid) && !res.values().any(|r| r.row_id == m.id)
            });
            let taken: Vec<_> = taken.collect();
            self.note_removed(session_id, &taken);
            !taken.is_empty()
        };
        if removed {
            self.emit_pending(session_id);
            self.try_drain(session_id);
        }
        removed
    }

    /// Edit a queued prompt in place. Empty text + content removes it. Returns
    /// whether the row was still queued.
    pub fn edit_queued(
        &self,
        session_id: &str,
        id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> bool {
        if self.refuses_actor(session_id, None) {
            return false;
        }
        let editor = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let (found, settled) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            if self.refuses_edit(s, queue::Edit::Rewrite, Some(id)) {
                return false;
            }
            if text.trim().is_empty() && content.is_empty() {
                let settled =
                    submit::extract_notice_settlements(s.queue.iter().filter(|m| m.id == id));
                let taken: Vec<_> = s.queue.extract_if(.., |m| m.id == id).collect();
                self.note_removed(session_id, &taken);
                if s.editing.as_deref() == Some(id) {
                    s.editing = None;
                    s.editing_token = None;
                }
                (!taken.is_empty(), settled)
            } else if let Some(m) = s.queue.iter_mut().find(|m| m.id == id) {
                let settled = submit::extract_notice_settlements(std::iter::once(&*m));
                let authority_changed =
                    m.origin.as_ref() != Some(&editor) || m.initiator.as_ref() != Some(&editor);
                // A timer stays one, so that it still waits after a failed
                // automatic start.
                let timer = m.cmid.as_deref().is_some_and(automatic_restart::is_timer);
                if !settled.is_empty() || (authority_changed && !timer) {
                    m.cmid = None;
                }
                m.text = text;
                m.content = content;
                m.origin = Some(editor.clone());
                m.initiator = Some(editor);
                (true, settled)
            } else {
                (false, Vec::new())
            }
        };
        self.emit_pending_with_notice_ops(session_id, settled, Vec::new());
        self.try_drain(session_id);
        found
    }

    /// Drop a session's whole queue (preserving rows held by active steer reservations).
    pub fn clear_queue(&self, session_id: &str) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        let settled = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            if self.refuses_edit(s, queue::Edit::ClearAll, None) {
                return;
            }
            let settled = submit::extract_notice_settlements(
                s.queue
                    .iter()
                    .filter(|m| !s.steer_reservations.values().any(|r| r.row_id == m.id)),
            );
            let res = &s.steer_reservations;
            let taken = s
                .queue
                .extract_if(.., |m| !res.values().any(|r| r.row_id == m.id));
            let taken: Vec<_> = taken.collect();
            self.note_removed(session_id, &taken);
            // Keep scheduled-draft holds and holds on retained steer-reserved rows.
            let editing_kept = s.editing.as_deref().is_some_and(|id| {
                s.drafts.iter().any(|m| m.id == id) || s.queue.iter().any(|m| m.id == id)
            });
            if !editing_kept {
                s.editing = None;
                s.editing_token = None;
            }
            settled
        };
        self.emit_pending_with_notice_ops(session_id, settled, Vec::new());
    }

    /// [`Self::request_send_queued`] for the client command `command`. Only
    /// the requested row is sent: another terminal may remove or reorder it
    /// between the promotion and the dispatch, and the replacement head is not
    /// sent under this caller's authority. If the dispatch comes back for a
    /// transient wait, the row is held under `command`, so a replay finds it.
    /// Whether the row was still queued.
    pub fn request_send_queued_as(
        &self,
        session_id: &str,
        id: &str,
        caller: &crate::prompt_origin::RequestCaller,
        command: Option<&str>,
    ) -> bool {
        if self.is_managed_child(session_id)
            || self.refuses_send_now(session_id, id, caller, command, true)
            || !self.promote_queued(session_id, id, caller)
        {
            return false;
        }
        self.drain_head_inner(
            session_id,
            true,
            true,
            Some(caller),
            Some(id),
            false,
            command,
        );
        true
    }

    /// Move a queued prompt to the front under `caller`'s send intent. A
    /// held explicit send of another row it displaces ends with that write.
    pub fn promote_queued(
        &self,
        session_id: &str,
        id: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> bool {
        if self.refuses_actor(session_id, None) {
            return false;
        }
        if self.is_managed_child(session_id) {
            return false;
        }
        let trigger = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            if self.refuses_edit(s, queue::Edit::Promote, Some(id)) {
                return false;
            }
            let Some(pos) = s.queue.iter().position(|m| m.id == id) else {
                return false;
            };
            let mut m = s.queue.remove(pos);
            m.initiator = Some(trigger);
            s.queue.insert(0, m);
            self.settle_explicit_locked(session_id, s);
        }
        self.emit_pending(session_id);
        true
    }

    /// Move a queued prompt back to drafts.
    pub fn queued_to_draft(
        &self,
        session_id: &str,
        id: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        let actor = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let settled = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            if self.refuses_edit(s, queue::Edit::MoveToDrafts, Some(id)) {
                return;
            }
            if let Some(pos) = s.queue.iter().position(|m| m.id == id) {
                let mut m = s.queue.remove(pos);
                let settled = submit::extract_notice_settlements(std::iter::once(&m));
                if !settled.is_empty() {
                    m.cmid = None;
                }
                if !actor.is_owner() {
                    if m.origin.as_ref() != Some(&actor) {
                        m.cmid = None;
                    }
                    m.origin = Some(actor);
                }
                m.initiator = None;
                if s.editing.as_deref() == Some(id) {
                    s.editing = None;
                    s.editing_token = None;
                }
                s.drafts.push(m);
                settled
            } else {
                return;
            }
        };
        self.emit_pending_with_notice_ops(session_id, settled, Vec::new());
        self.try_drain(session_id);
    }

    fn take_due_deferred_drafts(s: &mut Session, keep_editing_id: Option<&str>) -> Vec<String> {
        let now = rule_now();
        let mut kept = Vec::new();
        let mut due = Vec::new();
        for draft_id in std::mem::take(&mut s.deferred_scheduled_drafts) {
            let schedule = s.drafts.iter().find(|m| m.id == draft_id);
            let draft = schedule::Draft {
                fire_at_ms: schedule.and_then(|m| Some(m.schedule.as_ref()?.fire_at_ms)),
                in_use: keep_editing_id == Some(draft_id.as_str())
                    || s.steer_reservations.values().any(|r| r.row_id == draft_id),
            };
            match draft.released(now) {
                schedule::DraftDue::Send => due.push(draft_id),
                schedule::DraftDue::Defer => kept.push(draft_id),
                schedule::DraftDue::Stale => {}
            }
        }
        s.deferred_scheduled_drafts = kept;
        due
    }

    pub(super) fn restored_steer_reservations(
        &self,
        session_id: &str,
    ) -> HashMap<String, SteerReservation> {
        let key = format!(
            "{}{session_id}",
            settings_keys::SESSION_STEER_RESERVATIONS_PREFIX
        );
        self.setting(&key)
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    pub(super) fn persist_steer_reservations(&self, session_id: &str) {
        let snapshot = {
            let sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get(session_id) else {
                return;
            };
            s.steer_reservations.clone()
        };
        let key = format!(
            "{}{session_id}",
            settings_keys::SESSION_STEER_RESERVATIONS_PREFIX
        );
        let value = if snapshot.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::to_value(&snapshot).unwrap_or(serde_json::Value::Null)
        };
        self.set_setting(key, value);
    }

    pub fn is_steer_reserved(&self, session_id: &str, row_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|s| s.steer_reservations.values().any(|r| r.row_id == row_id))
    }

    /// Reserve one exact draft or queued row before dispatching a current-turn
    /// steer so neither auto-drain, scheduled timers, nor concurrent edits can
    /// race the delivery. Fails closed if the row vanished, is already
    /// reserved, or its content changed since the caller read it.
    pub fn reserve_steer_source(
        &self,
        session_id: &str,
        operation: &str,
        source: &SteerSource,
        expected_text: &str,
        expected_content: &[serde_json::Value],
    ) -> Result<(), &'static str> {
        if self.refuses_actor(session_id, None) {
            return Err(ACTOR_REFUSAL);
        }
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return Err("This session no longer exists.");
            };
            if s.cold_tail.is_some() || self.reject_reserved_trash_mutation(s, None) {
                return Err("Session unavailable for steering.");
            }
            if s.steer_reservations
                .iter()
                .any(|(op, r)| op != operation && r.row_id == source.id)
                || (source.kind == SteerSourceKind::Draft
                    && s.activating_recovery_drafts.contains(&source.id))
            {
                return Err("The source message is already being delivered or moved.");
            }
            let rows = match source.kind {
                SteerSourceKind::Draft => &s.drafts,
                SteerSourceKind::Queued => &s.queue,
            };
            let Some(row) = rows.iter().find(|m| m.id == source.id) else {
                return Err("The source message is no longer available.");
            };
            if row.text.trim_end() != expected_text.trim_end() || row.content != expected_content {
                return Err("The source message was edited elsewhere.");
            }
            s.steer_reservations.insert(
                operation.to_owned(),
                SteerReservation {
                    kind: source.kind,
                    row_id: row.id.clone(),
                    text: row.text.clone(),
                    content: row.content.clone(),
                },
            );
        }
        self.persist_steer_reservations(session_id);
        Ok(())
    }

    /// Consume the reserved source row once the steer is admitted by the worker.
    /// Removes the row only if its content still matches the reservation.
    pub fn commit_steer_reservation(&self, session_id: &str, operation: &str) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        let outcome = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let Some(res) = s.steer_reservations.remove(operation) else {
                return;
            };
            match res.kind {
                SteerSourceKind::Draft => {
                    let pos = s.drafts.iter().position(|m| {
                        m.id == res.row_id && m.text == res.text && m.content == res.content
                    });
                    let had_schedule = pos.and_then(|i| s.drafts[i].schedule.as_ref()).is_some();
                    if let Some(i) = pos {
                        s.drafts.remove(i);
                    }
                    s.deferred_scheduled_drafts.retain(|d| d != &res.row_id);
                    if s.editing.as_deref() == Some(res.row_id.as_str()) {
                        s.editing = None;
                        s.editing_token = None;
                    }
                    (pos.is_some(), had_schedule, res.row_id, Vec::new(), false)
                }
                SteerSourceKind::Queued => {
                    let pos = s.queue.iter().position(|m| {
                        m.id == res.row_id && m.text == res.text && m.content == res.content
                    });
                    let settled = pos
                        .map(|i| submit::extract_notice_settlements(std::iter::once(&s.queue[i])))
                        .unwrap_or_default();
                    if let Some(i) = pos
                        && let Some(cmid) = s.queue.remove(i).cmid
                    {
                        self.forget_cancel(session_id, &cmid);
                    }
                    if s.editing.as_deref() == Some(res.row_id.as_str()) {
                        s.editing = None;
                        s.editing_token = None;
                    }
                    (pos.is_some(), false, res.row_id, settled, true)
                }
            }
        };
        self.persist_steer_reservations(session_id);
        let (removed, had_schedule, row_id, settled, is_queued) = outcome;
        if removed {
            if is_queued {
                self.emit_pending_with_notice_ops(session_id, settled, Vec::new());
                self.try_drain(session_id);
            } else {
                self.emit_pending(session_id);
                if had_schedule {
                    self.cancel_draft_timer(session_id, &row_id);
                    self.broadcast_session(session_id);
                }
            }
        }
    }

    /// Release a steer reservation after a definitive non-delivered outcome so
    /// the untouched source row resumes normal queue/timer eligibility.
    pub fn release_steer_reservation(&self, session_id: &str, operation: &str) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        let (was_queued, deferred_due, cancelled) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let Some(res) = s.steer_reservations.remove(operation) else {
                return;
            };
            let cancelled = self.drop_unsteered(s, &res.row_id);
            let keep = s.editing.clone();
            let due = Self::take_due_deferred_drafts(s, keep.as_deref());
            (res.kind == SteerSourceKind::Queued, due, cancelled)
        };
        self.persist_steer_reservations(session_id);
        if cancelled.is_some() {
            self.emit_pending(session_id);
            self.finish_cancel(session_id, cancelled.as_deref());
        }
        if was_queued {
            self.try_drain(session_id);
        }
        for draft_id in deferred_due {
            self.fire_scheduled_draft_at(session_id, &draft_id, None);
        }
    }

    /// Hold (`Some`) or release (`None`) a queued message or scheduled draft for
    /// editing. Broadcasts `editing` and `editing_token` to every client;
    /// releasing or displacing a hold retries auto-drain when the queue is
    /// unblocked and fires any scheduled draft whose fire time elapsed while held.
    pub fn set_queue_editing(&self, session_id: &str, id: Option<String>) -> u64 {
        self.set_queue_editing_with_token(session_id, id, None)
    }

    pub fn set_queue_editing_with_token(
        &self,
        session_id: &str,
        id: Option<String>,
        token: Option<String>,
    ) -> u64 {
        if self.refuses_actor(session_id, None) {
            return 0;
        }
        let (epoch, unblock_queue, deferred_due) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return 0;
            };
            if id.is_some() && self.reject_reserved_trash_mutation(s, None) {
                return 0;
            }
            s.editing_epoch = s.editing_epoch.wrapping_add(1);
            s.editing = id;
            s.editing_token = s.editing.as_ref().and(token);
            let editing_draft = s
                .editing
                .as_deref()
                .is_some_and(|cur| s.drafts.iter().any(|m| m.id == cur));
            let unblock_queue = s.editing.is_none() || editing_draft;
            let keep = s.editing.clone();
            let deferred = Self::take_due_deferred_drafts(s, keep.as_deref());
            (s.editing_epoch, unblock_queue, deferred)
        };
        self.publish_pending_snapshot(session_id, &[]);
        if unblock_queue {
            self.try_drain(session_id);
        }
        for draft_id in deferred_due {
            self.fire_scheduled_draft_at(session_id, &draft_id, None);
        }
        epoch
    }

    /// Release a disconnected editor only if no replacement connection has
    /// renewed the same transaction during the reload grace period.
    pub fn release_queue_editing_if_epoch(&self, session_id: &str, id: &str, epoch: u64) -> bool {
        if self.refuses_actor(session_id, None) {
            return false;
        }
        let released = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return false;
            };
            // A session that was an actor's in between names a recovery draft in
            // two ways.
            let row = |open: &str| open == id || open.strip_prefix("recovery-") == Some(id);
            if s.editing_epoch != epoch || !s.editing.as_deref().is_some_and(row) {
                return false;
            }
            s.editing = None;
            s.editing_token = None;
            s.editing_epoch = s.editing_epoch.wrapping_add(1);
            Some(Self::take_due_deferred_drafts(s, None))
        };
        if let Some(deferred_due) = released {
            self.publish_pending_snapshot(session_id, &[]);
            self.try_drain(session_id);
            for draft_id in deferred_due {
                self.fire_scheduled_draft_at(session_id, &draft_id, None);
            }
            return true;
        }
        false
    }

    /// Reorder one session's queue to the given id order, then re-broadcast +
    /// persist. Ids not in `order` keep their relative order at the end (a
    /// stable sort), so a stale/partial order can't drop messages. Also re-tries
    /// the drain in case the new head is now dispatchable.
    pub fn reorder_queue(&self, session_id: &str, order: &[String]) {
        self.reorder_queue_by(session_id, |_| Some(order.to_vec()));
    }

    /// `order` chooses from the queue as it is when its rows move, or nothing.
    fn reorder_queue_by(
        &self,
        session_id: &str,
        order: impl FnOnce(&[QueuedMessage]) -> Option<Vec<String>>,
    ) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            if self.refuses_edit(s, queue::Edit::Reorder, None) {
                return;
            }
            let Some(order) = order(&s.queue) else {
                return;
            };
            sort_by_id_order(&mut s.queue, &order, |m| &m.id);
            self.settle_explicit_locked(session_id, s);
        }
        // A held row moved off the head no longer carries its Send now.
        self.emit_pending(session_id);
        self.try_drain(session_id);
    }

    /// Reorder one session's drafts to the given id order (see `reorder_queue`).
    pub fn reorder_drafts(&self, session_id: &str, order: &[String]) {
        if self.refuses_actor(session_id, None) {
            return;
        }
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            if self.reject_reserved_trash_mutation(s, None) {
                return;
            }
            sort_by_id_order(&mut s.drafts, order, |m| &m.id);
        }
        self.emit_pending(session_id);
    }

    /// Reorder the session list to the given id order, then persist + broadcast.
    /// Submitted ids only permute names they include; existing ids are never dropped.
    pub fn reorder_sessions(&self, order: &[String]) {
        {
            let mut list = self.inner.order.lock();
            *list = merge_session_order(&list, order);
        }
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::UpdateSessionOrder {
                order: self.inner.order.lock().clone(),
            });
        }
        self.broadcast_sessions();
    }
}

#[cfg(test)]
mod characterization_tests;
#[cfg(test)]
mod drain_policy_tests;
#[cfg(test)]
mod session_actor_tests;
