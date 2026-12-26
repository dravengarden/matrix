//! Durable in-flight prompt handoff, atomic salvage requeue, and epoch-bound
//! dispatch guard release for [`Hub`] (R5-H1, R5-H2, R5-M7).

use super::*;
use crate::core::hub_managed_calls::{DeferredPendingFlush, PendingSave, StoreAckRx};
use crate::matrix_session_rules::Rules;
use crate::matrix_session_rules::queue::{return_position, uncertain};
use crate::store::{
    InFlightPromptMutation, InFlightPromptOp, apply_mutation_to_state, apply_op_to_state,
    encode_persisted_in_flight_state, parse_persisted_in_flight_state, persisted_in_flight_key,
};

pub struct PromptSalvageRequest {
    pub session_id: String,
    pub text: String,
    pub content: Vec<serde_json::Value>,
    pub cmid: Option<String>,
    pub origin: Option<crate::prompt_origin::DeliveryOrigin>,
    pub initiator: Option<crate::prompt_origin::DeliveryOrigin>,
    pub expected_in_flight_epoch: Option<u64>,
    pub command_id: String,
    pub receipt_key: String,
    pub require_tracked: bool,
}

pub struct PendingPromptSalvage {
    hub: std::sync::Weak<HubInner>,
    active: bool,
    session_id: String,
    added_message: Option<QueuedMessage>,
    cmid: Option<String>,
    expected_in_flight_epoch: Option<u64>,
    op: InFlightPromptOp,
}

impl Drop for PendingPromptSalvage {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Some(inner) = self.hub.upgrade() {
            let hub = Hub { inner };
            let sessions = hub.inner.sessions.lock();
            let mut claims = hub.inner.notice_claims.lock();
            if let Some(s) = sessions.get(&self.session_id) {
                hub.finish_in_flight_pending_commit(&self.session_id, s, &mut claims);
            } else {
                claims.in_flight_pending_commits.remove(&self.session_id);
            }
        }
    }
}

pub enum UndeliveredPromptSalvage {
    /// Applied immediately in memory (no durable store writer attached).
    NoStore { applied: bool },
    /// Persistence queue full or closed; caller must not ACK the receipt.
    Rejected(&'static str),
    /// Atomic SQL transaction admitted to FIFO store writer; await ack before commit/ACK.
    Pending(Box<PendingPromptSalvage>, StoreAckRx),
}

/// What a settled flight command changed for the caller.
#[derive(Default)]
pub(super) struct FlightOver {
    /// The next prompt may be considered.
    pub(super) freed: bool,
    /// The queue copy of the dispatch was dropped, so the queue changed.
    pub(super) copy_expired: bool,
}

impl Hub {
    pub(super) fn flight(s: &Session) -> flight::State {
        flight::State {
            taken: s.in_flight,
            epoch: s.in_flight_epoch,
            pending: s.dispatch_pending,
            ended: s.turn_completion_latched,
            turn: s.active_turn_id.clone(),
        }
    }

    /// Decide `command` with the flight rules and install the result. `None`
    /// when it concerns another dispatch or turn than the current one.
    pub(super) fn settle_flight(s: &mut Session, command: flight::Command) -> Option<FlightOver> {
        let turn_over = matches!(
            command,
            flight::Command::StatusChanged { .. } | flight::Command::StoppedAfterFailure
        );
        let whichever = matches!(
            command,
            flight::Command::Return {
                owner: flight::Owner::Current
            }
        );
        let decided = flight::Flight::decide(&Self::flight(s), command, rule_now()).ok()?;
        let flight::State {
            taken,
            epoch,
            pending,
            ended,
            turn,
        } = decided.state;
        s.in_flight = taken;
        s.in_flight_epoch = epoch;
        s.dispatch_pending = pending;
        s.turn_completion_latched = ended;
        s.active_turn_id = turn;
        let mut over = FlightOver::default();
        for event in decided.events {
            match event {
                flight::Event::Freed => {
                    over.freed = true;
                    if turn_over {
                        s.active_turn_compacting = false;
                    }
                }
                // A repeated Busy phase can be coalesced in the transcript,
                // but a different turn never inherits an echo authorization.
                flight::Event::TurnReplaced => s.active_echo = None,
                flight::Event::CopyExpired => {
                    let expected = (!whichever).then_some(epoch);
                    over.copy_expired = Self::clear_durable_handoff_head_if_matching(s, expected);
                }
            }
        }
        Some(over)
    }

    /// Whether the latest dispatch was of `cmid`.
    pub(super) fn dispatched_now(s: &Session, cmid: &str) -> bool {
        let mut recent = s.dispatched_cmids.iter();
        recent.any(|seen| seen.cmid == cmid && seen.epoch == s.in_flight_epoch)
    }

    /// Whether a notice that came back as `returned` is on its way again and
    /// only its claim is missing. That dispatch answers for the notice: it
    /// holds the slot, and puts the notice back in the queue if it fails.
    /// The caller holds `pending_commit_lock`, so no claim can appear meanwhile.
    pub(super) fn notice_on_its_way(
        s: &Session,
        cmid: &str,
        claimed_by: Option<&str>,
        returned: Option<&str>,
    ) -> bool {
        s.in_flight
            && s.dispatch_pending == Some(s.in_flight_epoch)
            && Self::dispatched_now(s, cmid)
            && claimed_by.is_none_or(|command| Some(command) != returned)
    }

    /// Per-process Controller boot identity for binding in-flight dispatch epochs
    /// so post-restart salvage receipts never clear a new Controller's guard (R5-M7).
    #[must_use]
    pub fn boot_id(&self) -> &str {
        self.inner.boot_epoch.as_str()
    }

    /// Current `in_flight_epoch` when a dispatch currently owns the session guard.
    #[must_use]
    pub fn current_in_flight_epoch(&self, session_id: &str) -> Option<u64> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .filter(|s| s.in_flight)
            .map(|s| s.in_flight_epoch)
    }

    /// The queue as it must be stored: the visible rows plus the prompt whose
    /// dispatch started but whose durable worker handoff has not committed.
    pub(super) fn durable_queue_snapshot(s: &Session) -> Vec<QueuedMessage> {
        Self::durable_queue_with(s, &s.queue)
    }

    /// [`Self::durable_queue_snapshot`] for a planned next `queue`.
    pub(super) fn durable_queue_with(s: &Session, queue: &[QueuedMessage]) -> Vec<QueuedMessage> {
        let mut queue = queue.to_vec();
        if let Some((epoch, head)) = s.durable_handoff_head.as_ref()
            && Self::flight(s).keeps_copy(*epoch)
            && !head.cmid.as_deref().is_some_and(|cid| {
                queue
                    .iter()
                    .any(|existing| existing.cmid.as_deref() == Some(cid))
            })
            && !queue.iter().any(|existing| existing.id == head.id)
        {
            let index = return_position(s.explicit_head());
            queue.insert(index.min(queue.len()), head.clone());
        }
        queue
    }

    /// Claim the idle session for `row` without ever listing it as queued. The
    /// row stays in the durable queue until its worker handoff commits, exactly
    /// as a drained queue head does; callers save it before sending the request.
    pub(super) fn begin_direct_dispatch(
        &self,
        session_id: &str,
        s: &mut Session,
        mut row: QueuedMessage,
        explicit: bool,
        trigger: crate::prompt_origin::DeliveryOrigin,
    ) -> DispatchReq {
        let dispatch_origin =
            crate::prompt_origin::compute_dispatch_origin(row.origin.as_ref(), Some(&trigger));
        let dispatch_cmid = hub_dispatch_origin::ensure_dispatch_cmid(row.cmid.take());
        row.cmid = Some(dispatch_cmid.clone());
        row.schedule = None;
        row.explicit = None;
        Self::settle_flight(s, flight::Command::Dispatch);
        // A completion notice's own delivery ledger brings it back.
        s.durable_handoff_head =
            (!crate::agent_model::is_runtime_ledger_notice_cmid(&dispatch_cmid))
                .then(|| (s.in_flight_epoch, row.clone()));
        Self::note_dispatched(s, Some(&dispatch_cmid));
        DispatchReq {
            ownership: DispatchOwnership::new(self, session_id, s.in_flight_epoch),
            session_id: session_id.to_owned(),
            text: row.text,
            content: row.content,
            cmid: Some(dispatch_cmid),
            explicit,
            origin: row.origin,
            initiator: row.initiator,
            dispatch_origin,
            trigger,
        }
    }

    /// Write the session's durable queue and drafts under the lock that changed
    /// them, so no other write can come between the change and its save.
    pub(super) fn save_pending_locked(&self, session_id: &str, s: &mut Session, save: PendingSave) {
        self.settle_explicit_locked(session_id, s);
        let retired_dispatches = s.pending_retired_dispatches.clone();
        let mut claims = self.inner.notice_claims.lock();
        if let Some(deferred) = claims.in_flight_pending_commits.get_mut(session_id) {
            // An acknowledged pending commit is in flight for this session.
            // Defer the snapshot until that commit finishes so a pre-commit
            // Hub view can NEVER overwrite a committed edit, parked draft,
            // or requeued notice in the FIFO store channel.
            deferred.dirty = true;
            deferred.settled_notices.extend(save.settled_notices);
            deferred.released_claims.extend(save.released_claims);
            deferred.retired_dispatches.extend(retired_dispatches);
            deferred.consumed_wakeup = save.consumed_wakeup.or(deferred.consumed_wakeup);
        } else if let Some(tx) = self.inner.store_tx.as_ref() {
            let sent = tx.send(StoreWrite::UpdatePending {
                session_id: session_id.to_owned(),
                queue: Self::durable_queue_snapshot(s),
                drafts: s.drafts.clone(),
                settled_notices: save.settled_notices,
                released_claims: save.released_claims,
                retired_dispatches,
                require_claim_release: false,
                ack_id: None,
                consumed_wakeup: save.consumed_wakeup,
                ticket: self.save_ticket(session_id, s),
            });
            claims.note_pending_save(session_id, sent);
        }
        drop(claims);
        self.write_receipts_locked(session_id, s);
    }

    /// Wait until every prompt this session accepted so far is in the Store.
    /// `false` when that is still unproven after `within`: the save may yet
    /// commit, so the caller must not report the prompt as refused.
    pub async fn pending_saved(&self, session_id: &str, within: std::time::Duration) -> bool {
        if !self.has_store_writer() {
            return true;
        }
        tokio::time::timeout(within, async {
            loop {
                if self.resave_refused_pending(session_id)
                    && let Some(ack) = self.session_store_barrier(session_id)
                    && matches!(ack.await, Ok(Ok(true)))
                {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .is_ok()
    }

    /// Whether the session's pending state is on its way to the Store, trying
    /// again a save the full write queue refused.
    fn resave_refused_pending(&self, session_id: &str) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(session_id) else {
            return true;
        };
        let refused = self
            .inner
            .notice_claims
            .lock()
            .refused_pending_saves
            .contains(session_id);
        if refused {
            self.save_pending_locked(session_id, s, PendingSave::default());
        }
        let claims = self.inner.notice_claims.lock();
        !claims.refused_pending_saves.contains(session_id)
            && !claims.in_flight_pending_commits.contains_key(session_id)
    }

    /// Turn restored rows whose worker handoff also committed into recovery
    /// drafts. The prompt may have reached the provider, so it stays visible
    /// but only a person can send it again.
    pub(super) fn park_handed_off_rows(
        &self,
        session_id: &str,
        queue: &mut Vec<QueuedMessage>,
        drafts: &mut Vec<QueuedMessage>,
    ) -> bool {
        let key = persisted_in_flight_key(session_id);
        let state = parse_persisted_in_flight_state(self.setting(&key).as_ref());
        let handed_off = |row: &mut QueuedMessage| {
            row.cmid.as_deref().is_some_and(|cmid| {
                uncertain(
                    Self::records_cmid(&state, cmid),
                    crate::agent_model::is_runtime_ledger_notice_cmid(cmid),
                )
            })
        };
        let before = drafts.len();
        drafts.extend(queue.extract_if(.., handed_off).map(|mut row| {
            row.id = crate::model::short_id::mint_m("recovery");
            row.schedule = None;
            row.explicit = None;
            row
        }));
        before != drafts.len()
    }

    /// Delay a handoff's acknowledgement, and with it the transmission, until
    /// no queue copy of the prompt can remain stored. A queue commit that was
    /// already under way may have captured the copy and may store it after the
    /// handoff; a restart would then send a delivered prompt again.
    fn acknowledge_without_copy(
        &self,
        runtime: &tokio::runtime::Handle,
        session_id: &str,
        handoff: StoreAckRx,
    ) -> StoreAckRx {
        let (done, settled) = tokio::sync::oneshot::channel();
        let hub = self.clone();
        let session_id = session_id.to_owned();
        runtime.spawn(async move {
            let mut outcome = handoff
                .await
                .unwrap_or_else(|_| Err("persistence stopped during prompt handoff".to_owned()));
            if matches!(outcome, Ok(true)) {
                // Whoever held a snapshot is done once this lock was free.
                drop(hub.pending_commit_lock(&session_id).await);
                hub.inner
                    .notice_claims
                    .lock()
                    .refused_pending_saves
                    .insert(session_id.clone());
                if !hub
                    .pending_saved(&session_id, std::time::Duration::from_secs(60))
                    .await
                {
                    outcome = Err("prompt handoff left an unconfirmed queue copy".to_owned());
                }
            }
            let _ = done.send(outcome);
        });
        settled
    }

    /// Whether the prompt was handed to a Machine and is still on record there.
    pub(super) fn handed_over(&self, session_id: &str, cmid: &str) -> bool {
        let stored = self.setting(&persisted_in_flight_key(session_id));
        Self::records_cmid(&parse_persisted_in_flight_state(stored.as_ref()), cmid)
    }

    pub(super) fn records_cmid(state: &crate::store::PersistedInFlightState, cmid: &str) -> bool {
        state
            .prompts
            .iter()
            .any(|entry| entry.prompt.get("cmid").and_then(serde_json::Value::as_str) == Some(cmid))
    }

    pub(super) fn clear_durable_handoff_head_if_matching(
        s: &mut Session,
        expected_epoch: Option<u64>,
    ) -> bool {
        let should_clear = match (s.durable_handoff_head.as_ref(), expected_epoch) {
            (Some((epoch, _)), Some(expected)) => *epoch == expected,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if should_clear {
            s.durable_handoff_head = None;
        }
        should_clear
    }

    pub(super) fn release_matching_in_flight_guard(
        s: &mut Session,
        cmid: Option<&str>,
        expected_epoch: Option<u64>,
    ) {
        let owner = flight::owner(&s.dispatched_cmids, cmid, expected_epoch, s.in_flight_epoch);
        Self::settle_flight(s, flight::Command::Return { owner });
        if let Some(c) = cmid
            && !flight::forget(&mut s.dispatched_cmids, c, expected_epoch)
        {
            hub_dispatch_origin::remove_pending_echo(s, c);
        }
    }

    /// Mirror an already-committed `InFlightPromptOp` into Hub's in-memory settings
    /// cache without emitting a duplicate `StoreWrite::PutSetting`.
    pub fn mirror_in_flight_op_memory_only(&self, session_id: &str, op: &InFlightPromptOp) {
        let key = persisted_in_flight_key(session_id);
        let mut settings = self.inner.settings.lock();
        let mut state = parse_persisted_in_flight_state(settings.get(&key));
        if apply_op_to_state(&mut state, op) {
            let encoded = encode_persisted_in_flight_state(&state);
            self.forget_ended_handoffs(session_id, &state.prompts);
            if encoded.is_null() {
                settings.remove(&key);
            } else {
                settings.insert(key, encoded);
                self.note_open_handoff(session_id);
            }
        }
    }

    /// Atomically admit a per-command durable in-flight prompt record AND transfer
    /// durable queue ownership out of `sessions.queue` in one FIFO SQL transaction
    /// BEFORE `send_pending` may transmit `CoreCommand::Prompt` (R5-H2).
    pub fn admit_durable_in_flight_prompt(
        &self,
        session_id: &str,
        command_id: &str,
        prompt: serde_json::Value,
    ) -> Result<Option<StoreAckRx>, &'static str> {
        let mut sessions = self.inner.sessions.lock();
        let (queue, drafts, prior_handoff) = if let Some(s) = sessions.get_mut(session_id) {
            let prior = s
                .durable_handoff_head
                .take_if(|(epoch, _)| *epoch == s.in_flight_epoch);
            (s.queue.clone(), s.drafts.clone(), prior)
        } else {
            (Vec::new(), Vec::new(), None)
        };
        let Some(tx) = self.inner.store_tx.as_ref() else {
            drop(sessions);
            let op = InFlightPromptOp::Upsert {
                command_id: command_id.to_owned(),
                prompt,
                update_pending_queue: false,
            };
            self.mirror_in_flight_op_memory_only(session_id, &op);
            return Ok(None);
        };
        // The queue of an actor's session is in the ledger. What the main Store has of
        // it stays as it was at the move, and its fence refuses the whole write.
        let of_actor = self.is_actor_session(session_id);
        let runtime = tokio::runtime::Handle::try_current().ok();
        let mut claims = self.inner.notice_claims.lock();
        // Every other queue writer holds the commit fence or the commit lock
        // from its snapshot until its write is done.
        let overlapped = prior_handoff.is_some()
            && (claims.in_flight_pending_commits.contains_key(session_id)
                || claims.commit_lock_held(session_id));
        if overlapped && runtime.is_none() {
            if let Some(s) = sessions.get_mut(session_id) {
                s.durable_handoff_head = prior_handoff;
            }
            return Err("another queue commit is in progress during prompt handoff");
        }
        let update_pending_queue =
            if let Some(deferred) = claims.in_flight_pending_commits.get_mut(session_id) {
                // Keep FIFO safety with an active conditional commit: mark dirty so its
                // completion flushes the shrunk queue, while still committing the
                // per-command record durably before wire transmission.
                deferred.dirty |= !of_actor;
                false
            } else {
                !of_actor && sessions.contains_key(session_id)
            };
        let op = InFlightPromptOp::Upsert {
            command_id: command_id.to_owned(),
            prompt,
            update_pending_queue,
        };
        let (ack_id, rx) = self.inner.store_acks.allocate();
        let sent = tx.send(StoreWrite::UpdatePendingInFlight {
            session_id: session_id.to_owned(),
            queue,
            drafts,
            op,
            ack_id: Some(ack_id),
        });
        if !sent {
            self.inner.store_acks.cancel(ack_id);
            if let Some(prior) = prior_handoff
                && let Some(s) = sessions.get_mut(session_id)
            {
                s.durable_handoff_head = Some(prior);
            }
            return Err("persistence queue full or closed for in-flight prompt");
        }
        drop(claims);
        drop(sessions);
        Ok(Some(match runtime.filter(|_| overlapped) {
            Some(runtime) => self.acknowledge_without_copy(&runtime, session_id, rx),
            None => rx,
        }))
    }

    /// Retire tracked in-flight prompt records in both in-memory cache and durable
    /// storage via FIFO `StoreWrite::MutateInFlightPrompts` without clobbering
    /// `seen_receipts` or unrelated concurrent commands.
    pub fn mutate_in_flight_prompts(&self, session_id: &str, mutation: InFlightPromptMutation) {
        let key = persisted_in_flight_key(session_id);
        let changed = {
            let mut settings = self.inner.settings.lock();
            let mut state = parse_persisted_in_flight_state(settings.get(&key));
            let changed = apply_mutation_to_state(&mut state, &mutation);
            if changed {
                let encoded = encode_persisted_in_flight_state(&state);
                self.forget_ended_handoffs(session_id, &state.prompts);
                if encoded.is_null() {
                    settings.remove(&key);
                } else {
                    settings.insert(key, encoded);
                    self.note_open_handoff(session_id);
                }
            }
            changed
        };
        if let Some(tx) = self.inner.store_tx.as_ref() {
            // Always send when store is attached (even if in-memory cache was empty
            // across a race or before commit mirror) so SQL converges monotonically.
            let _ = changed;
            let _ = tx.send(StoreWrite::MutateInFlightPrompts {
                session_id: session_id.to_owned(),
                mutation,
            });
        }
    }

    /// Two-phase atomic non-notice `UndeliveredPrompt` salvage: commits receipt
    /// deduplication, tracked-prompt retirement, and `sessions.queue` insertion in
    /// ONE SQL transaction before mutating Hub or advancing `Frame::Ack` (R5-H1, R5-M7).
    ///
    /// Callers MUST hold [`Self::pending_commit_lock`] across preview, `ack_rx`,
    /// and [`Self::commit_undelivered_prompt_salvage`] / [`Self::abort_undelivered_prompt_salvage`].
    pub fn preview_and_send_undelivered_prompt_salvage(
        &self,
        req: PromptSalvageRequest,
    ) -> UndeliveredPromptSalvage {
        let PromptSalvageRequest {
            session_id,
            text,
            content,
            cmid,
            origin,
            initiator,
            expected_in_flight_epoch,
            command_id,
            receipt_key,
            require_tracked,
        } = req;
        let original = content.len();
        let content =
            crate::session_context::without_preamble(self, &session_id, cmid.as_deref(), content);
        let text = if content.len() < original {
            content
                .iter()
                .filter_map(|value| value.get("text").and_then(serde_json::Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            text
        };
        let op = InFlightPromptOp::Salvage {
            command_id,
            receipt_key,
            require_tracked,
        };
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(&session_id) else {
            return UndeliveredPromptSalvage::NoStore { applied: false };
        };
        let cancelled = self.is_cancelled(&session_id, cmid.as_deref());
        let already_queued = cmid
            .as_deref()
            .is_some_and(|c| s.queue.iter().any(|m| m.cmid.as_deref() == Some(c)));
        let added_message = (!already_queued && !cancelled).then(|| QueuedMessage {
            id: self.next_qid(),
            text,
            content,
            cmid: cmid.clone(),
            schedule: None,
            origin,
            initiator,
            explicit: None,
        });
        // Preserve any DIFFERENT newer prompt's durable handoff head in the persisted queue.
        let mut next_queue = if s
            .durable_handoff_head
            .as_ref()
            .is_some_and(|(epoch, _)| expected_in_flight_epoch != Some(*epoch))
        {
            Self::durable_queue_snapshot(s)
        } else {
            s.queue.clone()
        };
        if cancelled {
            next_queue.retain(|m| m.cmid != cmid);
        }
        if let Some(msg) = added_message.as_ref() {
            let index = return_position(s.explicit_head());
            next_queue.insert(index.min(next_queue.len()), msg.clone());
        }
        let drafts = s.drafts.clone();

        let Some(tx) = self.inner.store_tx.as_ref() else {
            // Pure in-memory mode: enforce identical dedup + require_tracked semantics.
            let key = persisted_in_flight_key(&session_id);
            let applied = {
                let mut settings = self.inner.settings.lock();
                let mut state = parse_persisted_in_flight_state(settings.get(&key));
                let applied = apply_op_to_state(&mut state, &op);
                if applied {
                    let encoded = encode_persisted_in_flight_state(&state);
                    self.forget_ended_handoffs(&session_id, &state.prompts);
                    if encoded.is_null() {
                        settings.remove(&key);
                    } else {
                        settings.insert(key, encoded);
                        self.note_open_handoff(&session_id);
                    }
                }
                applied
            };
            if !applied {
                return UndeliveredPromptSalvage::NoStore { applied: false };
            }
            if let Some(msg) = added_message {
                let index = return_position(s.explicit_head());
                s.queue.insert(index.min(s.queue.len()), msg);
            }
            if cancelled {
                s.queue.retain(|m| m.cmid != cmid);
            }
            Self::release_matching_in_flight_guard(s, cmid.as_deref(), expected_in_flight_epoch);
            let queue = s.queue.clone();
            let drafts = s.drafts.clone();
            drop(sessions);
            self.broadcast_pending_snapshot(&session_id, &queue, &drafts);
            if cancelled {
                self.finish_cancel(&session_id, cmid.as_deref());
            }
            self.try_drain(&session_id);
            return UndeliveredPromptSalvage::NoStore { applied: true };
        };

        let (ack_id, rx) = self.inner.store_acks.allocate();
        let sent = tx.send(StoreWrite::UpdatePendingInFlight {
            session_id: session_id.clone(),
            queue: next_queue,
            drafts,
            op: op.clone(),
            ack_id: Some(ack_id),
        });
        if !sent {
            self.inner.store_acks.cancel(ack_id);
            return UndeliveredPromptSalvage::Rejected(
                "persistence queue full or closed for undelivered prompt salvage",
            );
        }
        let mut claims = self.inner.notice_claims.lock();
        claims
            .in_flight_pending_commits
            .insert(session_id.clone(), DeferredPendingFlush::default());
        UndeliveredPromptSalvage::Pending(
            Box::new(PendingPromptSalvage {
                hub: Arc::downgrade(&self.inner),
                active: true,
                session_id,
                added_message,
                cmid,
                expected_in_flight_epoch,
                op,
            }),
            rx,
        )
    }

    pub fn commit_undelivered_prompt_salvage(&self, preview: &mut PendingPromptSalvage) {
        if !preview.active {
            return;
        }
        preview.active = false;
        self.mirror_in_flight_op_memory_only(&preview.session_id, &preview.op);
        let (queue, drafts, cancelled) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(&preview.session_id) else {
                self.inner
                    .notice_claims
                    .lock()
                    .in_flight_pending_commits
                    .remove(&preview.session_id);
                return;
            };
            // Also when the cancel came while the return was being stored.
            let cancelled = self.is_cancelled(&preview.session_id, preview.cmid.as_deref());
            if cancelled {
                s.queue.retain(|m| m.cmid != preview.cmid);
            } else if let Some(msg) = preview.added_message.as_ref() {
                let already = preview
                    .cmid
                    .as_deref()
                    .is_some_and(|c| s.queue.iter().any(|m| m.cmid.as_deref() == Some(c)));
                if !already {
                    let index = return_position(s.explicit_head());
                    s.queue.insert(index.min(s.queue.len()), msg.clone());
                }
            }
            Self::release_matching_in_flight_guard(
                s,
                preview.cmid.as_deref(),
                preview.expected_in_flight_epoch,
            );
            let queue = s.queue.clone();
            let drafts = s.drafts.clone();
            let mut claims = self.inner.notice_claims.lock();
            self.finish_in_flight_pending_commit(&preview.session_id, s, &mut claims);
            (queue, drafts, cancelled)
        };
        self.broadcast_pending_snapshot(&preview.session_id, &queue, &drafts);
        if cancelled {
            if preview.added_message.is_some() {
                self.emit_pending(&preview.session_id);
            }
            self.finish_cancel(&preview.session_id, preview.cmid.as_deref());
        }
        self.try_drain(&preview.session_id);
    }

    pub fn abort_undelivered_prompt_salvage(&self, preview: &mut PendingPromptSalvage) {
        if !preview.active {
            return;
        }
        preview.active = false;
        let sessions = self.inner.sessions.lock();
        let mut claims = self.inner.notice_claims.lock();
        if let Some(s) = sessions.get(&preview.session_id) {
            self.finish_in_flight_pending_commit(&preview.session_id, s, &mut claims);
        } else {
            claims.in_flight_pending_commits.remove(&preview.session_id);
        }
    }
}

pub(super) fn estimated_in_flight_write_bytes(
    session_id: &str,
    queue: &[QueuedMessage],
    drafts: &[QueuedMessage],
    op: &InFlightPromptOp,
) -> usize {
    let op_bytes = match op {
        InFlightPromptOp::Upsert {
            command_id, prompt, ..
        } => command_id
            .len()
            .saturating_add(estimated_json_bytes(prompt)),
        InFlightPromptOp::Salvage {
            command_id,
            receipt_key,
            ..
        } => command_id.len().saturating_add(receipt_key.len()),
    };
    queue.iter().chain(drafts.iter()).fold(
        session_id.len().saturating_add(64).saturating_add(op_bytes),
        |size, message| {
            size.saturating_add(message.id.len())
                .saturating_add(message.text.len())
                .saturating_add(message.cmid.as_deref().map_or(0, str::len))
                .saturating_add(message.content.iter().fold(64usize, |size, block| {
                    size.saturating_add(estimated_json_bytes(block))
                }))
        },
    )
}
