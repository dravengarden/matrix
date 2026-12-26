//! Owner queue withdrawals, recovery parking, and queue inspection for
//! durable managed-call completion notices.

use super::types::{DeferredPendingFlush, affected_row_ids, apply_withdrawal_to_lists};
use super::*;
use crate::core::hub_queue::LateCancel;

/// Whether the transcript has the prompt `cmid`. Where nobody can ask again, one that is
/// not clear counts as not shown: a draft too many says so, and a text that is gone does not.
fn is_shown(s: &Session, cmid: &str) -> bool {
    shows(s, cmid) == Some(true)
}

/// The rule of `Store::shows_notice` for what this process has in memory: a message that
/// names a notice but came from somebody else says nothing about it. None: not clear.
fn shows(s: &Session, cmid: &str) -> Option<bool> {
    let named =
        |entry: &&Envelope| entry.cmid.as_deref() == Some(cmid) && is_user_message_chunk(entry);
    let was_shown = (s.dispatched_cmids.iter()).any(|seen| seen.cmid == cmid && seen.echoed);
    let kind = crate::agent_model::NoticeKind::from_cmid(cmid).filter(|kind| kind.rebindable());
    let Some(kind) = kind else {
        return Some(was_shown || s.log.iter().any(|entry| named(&entry)));
    };
    let mut others = false;
    for entry in s.log.iter().filter(named) {
        let Event::Update { update } = &entry.event else {
            continue;
        };
        if crate::store::Store::is_echo_of_notice(kind, update) {
            let origin = s.dispatched_origins.get(cmid).map(|sent| &sent.origin);
            let ours =
                origin.is_none_or(|origin| crate::store::Store::is_origin_of_notice(kind, origin));
            return ours.then_some(true);
        }
        others = true;
    }
    // The message itself may be gone from memory. Then nobody knows whose it was.
    if was_shown && !others {
        None
    } else {
        Some(false)
    }
}

/// The ID of the draft of a notice, the same for one command however it is made, also after
/// a restart. The prefix says that the agent may have it: every client shows that with the
/// draft, and only a person who asks for this draft sends it.
fn notice_draft_id(command: &str) -> String {
    format!("recovery-notice-{command}")
}

/// Whether this notice no longer depends on `command`: it is queued, or claimed by another
/// command, whose own end keeps it.
fn is_elsewhere(s: &Session, claims: &NoticeClaims, key: &(String, String), command: &str) -> bool {
    (s.queue.iter()).any(|row| row.cmid.as_deref() == Some(key.1.as_str()))
        || (claims.active.get(key)).is_some_and(|(_, current)| current != command)
}

impl Hub {
    /// Preview parking one or more unacknowledged `call-notice:` prompts as
    /// plain drafts (`cmid: None`) with `execution_recovery_parked`, fence the
    /// session's pending snapshots, and enqueue the atomic FIFO
    /// `StoreWrite::UpdatePending` UNDER `sessions.lock()`. Each prompt comes with its
    /// command. One that the transcript shows, or that is queued, has left again or is a
    /// draft since, gets no draft.
    pub fn preview_park_recovery_notices(
        &self,
        session_id: &str,
        prompts: &[(String, String, Vec<serde_json::Value>, String)],
    ) -> Option<(PendingRecoveryPark, StoreAckRx)> {
        self.preview_park(session_id, prompts, false)
    }

    /// `asks_again`: nothing is stored while the transcript of one is not clear. That is
    /// decided under the same lock as the draft.
    fn preview_park(
        &self,
        session_id: &str,
        prompts: &[(String, String, Vec<serde_json::Value>, String)],
        asks_again: bool,
    ) -> Option<(PendingRecoveryPark, StoreAckRx)> {
        if prompts.is_empty() {
            return None;
        }
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        // A move to an actor puts its fence up under the same lock.
        if self.work_owner(session_id) != crate::core::WorkOwner::Hub {
            return None;
        }
        let queue = Self::durable_queue_snapshot(s);
        let mut drafts = s.drafts.clone();
        let mut added_drafts = Vec::with_capacity(prompts.len());
        let mut settled_notices = Vec::with_capacity(prompts.len());
        for (command, text, content, cid) in prompts {
            let key = (session_id.to_owned(), cid.clone());
            // Its wait for an answer may have ended while this waited for its turn.
            // The text says nothing: two notices can have the same one. A draft without
            // a name was stored together with the end of its notice.
            let id = notice_draft_id(command);
            let made = self
                .inner
                .lost_drafts
                .lock()
                .get(&key)
                .map(|made| made.id.clone());
            let kept =
                (s.drafts.iter()).any(|draft| draft.id == id || Some(&draft.id) == made.as_ref());
            if kept
                || is_shown(s, cid)
                || is_elsewhere(s, &self.inner.notice_claims.lock(), &key, command)
            {
                continue;
            }
            if asks_again && shows(s, cid).is_none() {
                return None;
            }
            let draft = QueuedMessage {
                // The same after a restart, so that nothing makes it twice.
                id,
                text: text.clone(),
                content: content.clone(),
                cmid: None,
                schedule: None,
                origin: Some(crate::prompt_origin::DeliveryOrigin::cowboy("managed_call")),
                initiator: None,
                explicit: None,
            };
            drafts.push(draft.clone());
            added_drafts.push(draft);
            settled_notices.push((cid.clone(), "execution_recovery_parked".to_owned()));
        }
        let rx = self.send_acked_update_pending(
            session_id,
            queue,
            drafts,
            settled_notices.clone(),
            Vec::new(),
            false,
        )?;
        let mut claims = self.inner.notice_claims.lock();
        for (cid, _) in &settled_notices {
            claims
                .withdrawing
                .insert((session_id.to_owned(), cid.clone()));
        }
        claims
            .in_flight_pending_commits
            // Until it is stored, the session has rows that the Store may not have.
            .insert(
                session_id.to_owned(),
                DeferredPendingFlush {
                    dirty: true,
                    ..Default::default()
                },
            );
        Some((
            PendingRecoveryPark {
                hub: Arc::downgrade(&self.inner),
                active: true,
                session_id: session_id.to_owned(),
                added_drafts,
                settled_notices,
            },
            rx,
        ))
    }

    /// Apply an already-committed durable recovery park to `Hub`.
    pub fn commit_park_recovery_notices(&self, preview: &mut PendingRecoveryPark) {
        if !preview.active {
            return;
        }
        preview.active = false;
        let (queue, drafts) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(&preview.session_id) else {
                let mut claims = self.inner.notice_claims.lock();
                for (cid, _) in &preview.settled_notices {
                    claims
                        .withdrawing
                        .remove(&(preview.session_id.clone(), cid.clone()));
                }
                claims.in_flight_pending_commits.remove(&preview.session_id);
                return;
            };
            for (draft, (cid, _)) in preview.added_drafts.iter().zip(&preview.settled_notices) {
                self.note_lost_draft(&preview.session_id, s, cid, draft, false);
                s.drafts.push(draft.clone());
            }
            let mut claims = self.inner.notice_claims.lock();
            let queue = s.queue.clone();
            let drafts = s.drafts.clone();
            for (cid, _) in &preview.settled_notices {
                let key = (preview.session_id.clone(), cid.clone());
                claims.withdrawing.remove(&key);
                claims.active.remove(&key);
                claims.pending_releases.remove(&key);
            }
            self.finish_in_flight_pending_commit(&preview.session_id, s, &mut claims);
            (queue, drafts)
        };
        self.broadcast_pending_snapshot(&preview.session_id, &queue, &drafts);
    }

    pub(in crate::core) fn record_parked_recovery_cmid(
        claims: &mut NoticeClaims,
        session_id: &str,
        cmid: &str,
    ) -> bool {
        let entry = claims
            .parked_recovery_cmids
            .entry(session_id.to_owned())
            .or_default();
        if entry.iter().any(|c| c == cmid) {
            return false;
        }
        while entry.len() >= 64 {
            entry.pop_front();
        }
        entry.push_back(cmid.to_owned());
        true
    }

    /// Abort a durable recovery park without mutating `Hub.drafts`, lifting its
    /// fences and flushing any deferred pending snapshot.
    pub fn abort_park_recovery_notices(&self, preview: &mut PendingRecoveryPark) {
        if !preview.active {
            return;
        }
        preview.active = false;
        let sessions = self.inner.sessions.lock();
        let mut claims = self.inner.notice_claims.lock();
        for (cid, _) in &preview.settled_notices {
            claims
                .withdrawing
                .remove(&(preview.session_id.clone(), cid.clone()));
        }
        if let Some(s) = sessions.get(&preview.session_id) {
            self.finish_in_flight_pending_commit(&preview.session_id, s, &mut claims);
        } else {
            claims.in_flight_pending_commits.remove(&preview.session_id);
        }
    }

    /// Atomically inspect and apply an owner queue mutation under ONE `sessions`
    /// lock:
    /// - If no queued `call-notice:` row is affected, applies the mutation right
    ///   there under the same lock so a concurrently arriving notice can never
    ///   be wiped by an unlocked second pass (`OwnerQueueMutation::AppliedSync`).
    /// - If one or more queued `call-notice:` rows are affected, installs the
    ///   withdrawal (for BOTH affected notice `cmid`s AND every affected queue
    ///   `row_id`, so a mixed `ClearQueue` cannot drain a plain prompt ahead of
    ///   the notice while the durable commit is in flight) + pending-snapshot
    ///   fences and enqueues the acknowledged FIFO `StoreWrite::UpdatePending`
    ///   (`OwnerQueueMutation::CommitPending`).
    pub fn apply_or_preview_owner_notice_withdrawal(
        &self,
        session_id: &str,
        op: &OwnerNoticeWithdrawalOp<'_>,
    ) -> OwnerQueueMutation {
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return OwnerQueueMutation::AppliedSync(false);
            };
            if !matches!(op, OwnerNoticeWithdrawalOp::CancelSubmitted { .. })
                && self.reject_reserved_trash_mutation(s, None)
            {
                return OwnerQueueMutation::Rejected("Session is in Trash or being trashed");
            }
            if matches!(op, OwnerNoticeWithdrawalOp::EditQueued { .. })
                && s.meta
                    .execution_binding
                    .as_ref()
                    .is_some_and(|binding| binding.managed().is_some())
            {
                return OwnerQueueMutation::AppliedSync(false);
            }
            if let OwnerNoticeWithdrawalOp::CancelSubmitted { cmid } = op
                && self.cancel_steered(session_id, s, cmid)
            {
                return OwnerQueueMutation::TooLate;
            }
            let clear_ids = if matches!(op, OwnerNoticeWithdrawalOp::ClearQueue) {
                s.queue.iter().map(|m| m.id.clone()).collect()
            } else {
                HashSet::new()
            };
            let fenced_row_ids = affected_row_ids(&s.queue, op, &clear_ids);
            let mut queue = s.queue.clone();
            let mut drafts = s.drafts.clone();
            let mut editing = s.editing.clone();
            let (changed, settled_notices) =
                apply_withdrawal_to_lists(&mut queue, &mut drafts, &mut editing, op, &clear_ids);
            let widget_withdrawals: Vec<_> = s
                .queue
                .iter()
                .filter(|row| fenced_row_ids.contains(&row.id))
                .filter_map(|row| {
                    row.cmid
                        .as_ref()
                        .filter(|id| id.starts_with("widget-"))
                        .cloned()
                })
                .filter(|_| changed)
                .collect();
            if settled_notices.is_empty() && widget_withdrawals.is_empty() {
                if !changed {
                    if let OwnerNoticeWithdrawalOp::CancelSubmitted { cmid } = op
                        && self.cancel_late(session_id, s, cmid) == LateCancel::Uncertain
                    {
                        return OwnerQueueMutation::TooLate;
                    }
                    return OwnerQueueMutation::AppliedSync(false);
                }
                let before = std::mem::replace(&mut s.queue, queue);
                s.drafts = drafts;
                s.editing = editing;
                self.note_gone(session_id, s, &before);
                // A withdrawn held row's command ends with this write.
                self.save_pending_locked(session_id, s, PendingSave::default());
            } else {
                let mut claims = self.inner.notice_claims.lock();
                if claims.in_flight_pending_commits.contains_key(session_id) {
                    return OwnerQueueMutation::Rejected(
                        "another pending queue commit is in progress; retry shortly",
                    );
                }
                // Never persist a displaced intent; the commit settles it.
                crate::core::hub_queue::strip_displaced_intents(&mut queue);
                let mut retired = s.pending_retired_dispatches.clone();
                retired.extend(widget_withdrawals);
                let Some(rx) = self.send_acked_update_pending_with_retired(
                    session_id,
                    Self::durable_queue_with(s, &queue),
                    drafts.clone(),
                    settled_notices.clone(),
                    Vec::new(),
                    retired,
                    false,
                ) else {
                    return OwnerQueueMutation::Rejected(
                        "durable store writer unavailable; completion notice withdrawal was not committed",
                    );
                };
                for (cid, _) in &settled_notices {
                    claims
                        .withdrawing
                        .insert((session_id.to_owned(), cid.clone()));
                }
                for row_id in &fenced_row_ids {
                    claims
                        .withdrawing_row_ids
                        .insert((session_id.to_owned(), row_id.clone()));
                }
                claims
                    .in_flight_pending_commits
                    .insert(session_id.to_owned(), DeferredPendingFlush::default());
                return OwnerQueueMutation::CommitPending(
                    Box::new(PendingNoticeWithdrawal {
                        hub: Arc::downgrade(&self.inner),
                        active: true,
                        session_id: session_id.to_owned(),
                        queue,
                        drafts,
                        settled_notices,
                        clear_ids,
                        fenced_row_ids,
                    }),
                    rx,
                );
            }
        }
        self.publish_pending_snapshot(session_id, &[]);
        self.try_drain(session_id);
        OwnerQueueMutation::AppliedSync(true)
    }

    /// Atomically preview an owner queue mutation that affects one or more
    /// queued `call-notice:` rows, install its withdrawal + pending-snapshot
    /// fence, AND admit its acknowledged `StoreWrite::UpdatePending` to the
    /// FIFO store writer under the SAME `sessions` lock.
    pub fn preview_and_send_owner_notice_withdrawal(
        &self,
        session_id: &str,
        op: &OwnerNoticeWithdrawalOp<'_>,
    ) -> Option<Result<PendingNoticeWithdrawalCommit, &'static str>> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        if matches!(op, OwnerNoticeWithdrawalOp::EditQueued { .. })
            && s.meta
                .execution_binding
                .as_ref()
                .is_some_and(|binding| binding.managed().is_some())
        {
            return None;
        }
        let clear_ids = if matches!(op, OwnerNoticeWithdrawalOp::ClearQueue) {
            s.queue.iter().map(|m| m.id.clone()).collect()
        } else {
            HashSet::new()
        };
        let fenced_row_ids = affected_row_ids(&s.queue, op, &clear_ids);
        let mut queue = s.queue.clone();
        let mut drafts = s.drafts.clone();
        let mut editing = s.editing.clone();
        let (_, settled_notices) =
            apply_withdrawal_to_lists(&mut queue, &mut drafts, &mut editing, op, &clear_ids);
        if settled_notices.is_empty() {
            return None;
        }
        crate::core::hub_queue::strip_displaced_intents(&mut queue);
        let mut claims = self.inner.notice_claims.lock();
        if claims.in_flight_pending_commits.contains_key(session_id) {
            return Some(Err(
                "another pending queue commit is in progress; retry shortly",
            ));
        }
        let Some(rx) = self.send_acked_update_pending_with_retired(
            session_id,
            Self::durable_queue_with(s, &queue),
            drafts.clone(),
            settled_notices.clone(),
            Vec::new(),
            s.pending_retired_dispatches.clone(),
            false,
        ) else {
            return Some(Err(
                "durable store writer unavailable; completion notice withdrawal was not committed",
            ));
        };
        for (cid, _) in &settled_notices {
            claims
                .withdrawing
                .insert((session_id.to_owned(), cid.clone()));
        }
        for row_id in &fenced_row_ids {
            claims
                .withdrawing_row_ids
                .insert((session_id.to_owned(), row_id.clone()));
        }
        claims
            .in_flight_pending_commits
            .insert(session_id.to_owned(), DeferredPendingFlush::default());
        Some(Ok((
            PendingNoticeWithdrawal {
                hub: Arc::downgrade(&self.inner),
                active: true,
                session_id: session_id.to_owned(),
                queue,
                drafts,
                settled_notices,
                clear_ids,
                fenced_row_ids,
            },
            rx,
        )))
    }

    /// Release a withdrawal fence without mutating `Hub` when the durable store
    /// commit failed or was unavailable.
    pub fn abort_owner_notice_withdrawal(&self, preview: &mut PendingNoticeWithdrawal) {
        if !preview.active {
            return;
        }
        preview.active = false;
        {
            let sessions = self.inner.sessions.lock();
            let mut claims = self.inner.notice_claims.lock();
            for (cid, _) in &preview.settled_notices {
                claims
                    .withdrawing
                    .remove(&(preview.session_id.clone(), cid.clone()));
            }
            for row_id in &preview.fenced_row_ids {
                claims
                    .withdrawing_row_ids
                    .remove(&(preview.session_id.clone(), row_id.clone()));
            }
            if let Some(s) = sessions.get(&preview.session_id) {
                self.finish_in_flight_pending_commit(&preview.session_id, s, &mut claims);
            } else {
                claims.in_flight_pending_commits.remove(&preview.session_id);
            }
        }
        self.try_drain(&preview.session_id);
    }

    /// Apply an already-committed owner notice withdrawal to `Hub`, lifting the
    /// withdrawal + pending-snapshot fences, flushing any merged deferred
    /// snapshot under `sessions` lock, broadcasting, and draining any surviving head.
    pub fn commit_owner_notice_withdrawal(
        &self,
        preview: &mut PendingNoticeWithdrawal,
        op: &OwnerNoticeWithdrawalOp<'_>,
    ) -> bool {
        if !preview.active {
            return false;
        }
        preview.active = false;
        let (changed, queue, drafts) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(&preview.session_id) else {
                let mut claims = self.inner.notice_claims.lock();
                for (cid, _) in &preview.settled_notices {
                    claims
                        .withdrawing
                        .remove(&(preview.session_id.clone(), cid.clone()));
                }
                for row_id in &preview.fenced_row_ids {
                    claims
                        .withdrawing_row_ids
                        .remove(&(preview.session_id.clone(), row_id.clone()));
                }
                claims.in_flight_pending_commits.remove(&preview.session_id);
                return false;
            };
            let before = s.queue.clone();
            let (changed, _) = apply_withdrawal_to_lists(
                &mut s.queue,
                &mut s.drafts,
                &mut s.editing,
                op,
                &preview.clear_ids,
            );
            self.note_gone(&preview.session_id, s, &before);
            self.settle_explicit_locked(&preview.session_id, s);
            let queue = s.queue.clone();
            let drafts = s.drafts.clone();
            let mut claims = self.inner.notice_claims.lock();
            for (cid, _) in &preview.settled_notices {
                let key = (preview.session_id.clone(), cid.clone());
                claims.withdrawing.remove(&key);
                claims.active.remove(&key);
                claims.pending_releases.remove(&key);
            }
            for row_id in &preview.fenced_row_ids {
                claims
                    .withdrawing_row_ids
                    .remove(&(preview.session_id.clone(), row_id.clone()));
            }
            self.finish_in_flight_pending_commit(&preview.session_id, s, &mut claims);
            (changed, queue, drafts)
        };
        self.broadcast_pending_snapshot(&preview.session_id, &queue, &drafts);
        self.try_drain(&preview.session_id);
        changed
    }

    /// Return the exact queued row ID currently carrying `cmid`, if any.
    #[must_use]
    pub fn queued_row_id_by_cmid(&self, session_id: &str, cmid: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)?
            .queue
            .iter()
            .find(|m| m.cmid.as_deref() == Some(cmid))
            .map(|m| m.id.clone())
    }

    /// Remove a queued row ONLY IF its exact `row_id` AND `cmid` still match,
    /// preventing startup reconciliation from deleting a freshly reopened row.
    pub fn remove_queued_by_id_if_cmid(&self, session_id: &str, row_id: &str, cmid: &str) -> bool {
        let removed = {
            let mut sessions = self.inner.sessions.lock();
            sessions.get_mut(session_id).is_some_and(|s| {
                let before = s.queue.len();
                s.queue
                    .retain(|m| !(m.id == row_id && m.cmid.as_deref() == Some(cmid)));
                if s.editing.as_deref() == Some(row_id) && before != s.queue.len() {
                    s.editing = None;
                }
                before != s.queue.len()
            })
        };
        if removed {
            self.emit_pending(session_id);
        }
        removed
    }

    /// All currently queued completion notices across sessions as `(parent_session_id, completion_id)`.
    #[must_use]
    pub fn queued_call_notices(&self) -> Vec<(String, String)> {
        let sessions = self.inner.sessions.lock();
        let mut notices = Vec::new();
        for (id, s) in sessions.iter() {
            for row in &s.queue {
                if let Some(cmid) = row
                    .cmid
                    .as_deref()
                    .filter(|c| crate::agent_model::is_runtime_ledger_notice_cmid(c))
                {
                    notices.push((id.clone(), cmid.to_owned()));
                }
            }
        }
        notices
    }

    /// The tracked completion notice ID at the head of a session's queue, if any.
    #[must_use]
    pub fn queue_head_call_notice(&self, session_id: &str) -> Option<String> {
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)?
            .queue
            .first()
            .and_then(|row| row.cmid.as_deref())
            .filter(|cmid| crate::agent_model::is_runtime_ledger_notice_cmid(cmid))
            .map(str::to_owned)
    }

    /// Park an unacknowledged prompt as a draft during execution recovery.
    /// For a tracked completion notice, strips the reserved `cmid` so the parked draft is
    /// never rejected or re-bound to the notice lifecycle, clears any active
    /// claim, and records `execution_recovery_parked` atomically with the draft.
    pub fn park_recovery_draft(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
    ) {
        self.park_dispatched_draft(session_id, text, content, cmid, None);
    }

    /// The same for the prompt of `command`. False when no draft is needed: the
    /// transcript shows this notice, it has its draft, or it is back in the queue or has
    /// left again since.
    /// The in-flight record of any other prompt goes once its text is stored elsewhere.
    pub(crate) fn park_dispatched_draft(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: Option<String>,
        command: Option<&str>,
    ) -> bool {
        if let Some(id) = cmid.as_deref() {
            let reason = "nobody knows whether the prompt reached the agent".to_owned();
            let end = ActorPromptEnd::Unconfirmed { reason };
            if self.end_actor_prompt(session_id, Of::Message(id, None), end) {
                // The actor keeps the text itself.
                self.retire_handoff(session_id, command);
                return true;
            }
        }
        let Some(notice_cid) = cmid
            .as_deref()
            .filter(|id| crate::agent_model::is_runtime_ledger_notice_cmid(id))
            .map(str::to_owned)
        else {
            // A server-created recovery draft has no cmid. Its original operation
            // is acknowledged only after the draft and retirement commit together.
            let draft = QueuedMessage {
                id: format!("recovery-{}", self.next_qid()),
                text,
                content,
                cmid: None,
                schedule: None,
                origin: None,
                initiator: None,
                explicit: None,
            };
            self.park_ordinary_recovery_draft(session_id, cmid.clone(), draft, command);
            if let Some(cmid) = cmid.filter(|cmid| self.forget_cancel(session_id, cmid)) {
                self.report_uncertain_cancel(session_id, &cmid);
            }
            return true;
        };
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return true;
            };
            let mut claims = self.inner.notice_claims.lock();
            let key = (session_id.to_owned(), notice_cid.clone());
            let id = notice_draft_id(command.unwrap_or(&self.next_qid()));
            if is_shown(s, &notice_cid)
                || s.drafts.iter().any(|draft| draft.id == id)
                || command.is_some_and(|command| {
                    // On its way into the queue or to the owner.
                    claims.withdrawing.contains(&key) || is_elsewhere(s, &claims, &key, command)
                })
            {
                return false;
            }
            let draft = QueuedMessage {
                id,
                text,
                content,
                cmid: None,
                schedule: None,
                origin: Some(crate::prompt_origin::DeliveryOrigin::cowboy("managed_call")),
                initiator: None,
                explicit: None,
            };
            self.note_lost_draft(session_id, s, &notice_cid, &draft, false);
            s.drafts.push(draft);
            claims.active.remove(&key);
            claims.pending_releases.remove(&key);
        }
        self.emit_pending_with_notice_ops(
            session_id,
            vec![(notice_cid, "execution_recovery_parked".to_owned())],
            Vec::new(),
        );
        true
    }

    /// The echo of this prompt was seen, and its row is no longer in memory.
    #[cfg(test)]
    pub(crate) fn forget_echo_row(&self, session_id: &str, cmid: &str) {
        let mut sessions = self.inner.sessions.lock();
        let s = sessions.get_mut(session_id).unwrap();
        flight::remember(&mut s.dispatched_cmids, cmid, 1);
        for sent in &mut s.dispatched_cmids {
            sent.echoed |= sent.cmid == cmid;
        }
    }

    /// As after a restart, which knows a draft only by its ID.
    #[cfg(test)]
    pub(crate) fn forget_lost_drafts(&self) {
        self.inner.lost_drafts.lock().clear();
    }

    /// Whether the transcript of this process shows a notice. None: not clear.
    pub(crate) fn shows_notice(&self, session_id: &str, cmid: &str) -> Option<bool> {
        self.inspect_session(session_id, |s| shows(s, cmid))
            .unwrap_or(Some(false))
    }

    /// Keep the notice of `command` as a draft, in one write with the end of its delivery.
    /// Until that write is stored the claim stays, so the notice is not lost with this
    /// process, and nothing shows a draft that the Store does not have. True: a draft was
    /// made. False: it is shown, queued or claimed again. None: nothing was stored, because the
    /// transcript is not clear or this is no longer `decided` when its turn comes.
    pub(crate) async fn park_notice_durably(
        &self,
        session_id: &str,
        notice: &(String, String, Vec<serde_json::Value>, String),
        decided: impl Fn() -> bool,
    ) -> Option<bool> {
        // A return to the queue or a withdrawal that is being stored ends before this.
        let _guard = self.pending_commit_lock(session_id).await;
        if !decided() {
            return None;
        }
        let (mut preview, stored) =
            self.preview_park(session_id, std::slice::from_ref(notice), true)?;
        if !matches!(stored.await, Ok(Ok(true))) {
            self.abort_park_recovery_notices(&mut preview);
            return None;
        }
        let made = !preview.added_drafts.is_empty();
        self.commit_park_recovery_notices(&mut preview);
        // The echo came while the draft was being stored.
        if made && self.shows_notice(session_id, &notice.3) == Some(true) {
            self.withdraw_echoed_draft(session_id, &notice.3);
        }
        Some(made)
    }

    /// The browser parks a timed-out send using the deterministic draft cmid
    /// `recovery-<original>`. Use the SAME retirement transaction and fence as
    /// runtime recovery, rather than a second independent draft creation.
    pub(in crate::core) fn park_client_recovery_draft(
        &self,
        session_id: &str,
        original: String,
        draft: QueuedMessage,
    ) {
        if self.has_store_writer() && tokio::runtime::Handle::try_current().is_ok() {
            // A durable non-delivery requeue may already be committing. Let it
            // settle before deciding whether the original is queued or parked.
            let hub = self.clone();
            let sid = session_id.to_owned();
            self.spawn_teardown_requeue(async move {
                let _guard = hub.pending_commit_lock(&sid).await;
                hub.park_ordinary_recovery_draft(&sid, Some(original), draft, None);
            });
        } else {
            self.park_ordinary_recovery_draft(session_id, Some(original), draft, None);
        }
    }

    pub(in crate::core) fn recovery_park_committed(s: &Session, cmid: &str) -> bool {
        s.committed_parked_cmids.iter().any(|c| c == cmid)
            || s.dispatched_origins
                .get(cmid)
                .is_some_and(|record| record.undelivered_retired)
    }

    /// Include durable retirement (even after the draft has been sent or
    /// deleted), in-flight parking, and client drafts restored from an older
    /// Controller that did not record the original operation's retirement.
    pub(in crate::core) fn recovery_park_known(
        s: &Session,
        claims: &NoticeClaims,
        session_id: &str,
        cmid: &str,
    ) -> bool {
        Self::recovery_park_committed(s, cmid)
            || s.pending_retired_dispatches.iter().any(|c| c == cmid)
            || claims
                .parked_recovery_cmids
                .get(session_id)
                .is_some_and(|ids| ids.iter().any(|id| id == cmid))
            || s.drafts.iter().any(|row| {
                row.cmid
                    .as_deref()
                    .is_some_and(|id| id == cmid || id.strip_prefix("recovery-") == Some(cmid))
            })
    }

    /// An already-parked return settles only its own guard. Keep the original
    /// dispatch marker as admission evidence until the retirement commit lands.
    pub(in crate::core) fn release_parked_dispatch(
        s: &mut Session,
        cmid: &str,
        expected_epoch: Option<u64>,
    ) -> bool {
        hub_dispatch_origin::remove_pending_echo(s, cmid);
        let owner = flight::owner(
            &s.dispatched_cmids,
            Some(cmid),
            expected_epoch,
            s.in_flight_epoch,
        );
        s.in_flight && Self::settle_flight(s, flight::Command::Return { owner }).is_some()
    }

    fn park_ordinary_recovery_draft(
        &self,
        session_id: &str,
        cmid: Option<String>,
        draft: QueuedMessage,
        command: Option<&str>,
    ) {
        let ack_rx = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let client_park = draft.cmid.is_some();
            let mut claims = self.inner.notice_claims.lock();
            if let Some(cid) = cmid.as_deref() {
                // A late client timeout cannot create a draft of an already
                // accepted queue row or echoed prompt. Confirm both operations
                // so even a missed original receipt stops local recovery.
                if is_shown(s, cid)
                    || (client_park
                        && s.queue
                            .iter()
                            .chain(&s.drafts)
                            .any(|m| m.cmid.as_deref() == Some(cid)))
                {
                    drop(claims);
                    drop(sessions);
                    self.retire_handoff(session_id, command);
                    self.confirm_recovery_park(session_id, cid);
                    return;
                }
                let known = Self::recovery_park_known(s, &claims, session_id, cid);
                let committed = Self::recovery_park_committed(s, cid);
                Self::record_parked_recovery_cmid(&mut claims, session_id, cid);
                if !client_park {
                    // Even if the browser saved the draft first, retire the
                    // runtime's pending-echo authorization at its recovery edge.
                    hub_dispatch_origin::remove_pending_echo(s, cid);
                }
                // A parked prompt must not also remain in the durable handoff
                // queue. Keep its live guard until runtime reconciliation proves
                // the worker is idle; a browser timeout is NOT cancellation.
                let cleared_handoff = s
                    .durable_handoff_head
                    .as_ref()
                    .is_some_and(|(_, row)| row.cmid.as_deref() == Some(cid));
                if cleared_handoff {
                    s.durable_handoff_head = None;
                }
                if !client_park {
                    self.note_lost_draft(session_id, s, cid, &draft, known);
                }
                if !known {
                    s.drafts.push(draft);
                }
                if committed && !cleared_handoff {
                    drop(claims);
                    drop(sessions);
                    self.retire_handoff(session_id, command);
                    self.confirm_recovery_park(session_id, cid);
                    return;
                }
                if !s.dispatched_cmids.iter().any(|seen| seen.cmid == cid) {
                    Self::note_dispatched(s, Some(cid));
                    // Retirement deduplicates admission but is not a dispatch
                    // claiming the currently active turn's guard.
                    if let Some(seen) = s
                        .dispatched_cmids
                        .back_mut()
                        .filter(|seen| seen.cmid == cid)
                    {
                        seen.epoch = s.in_flight_epoch.wrapping_sub(1);
                    }
                }
                if !s.pending_retired_dispatches.iter().any(|c| c == cid) {
                    s.pending_retired_dispatches.push(cid.to_owned());
                }
            } else {
                s.drafts.push(draft);
            }
            // Never overwrite an unrelated in-flight durable handoff row.
            let retired = s.pending_retired_dispatches.clone();
            if !self.has_store_writer() {
                None
            } else if let Some(deferred) = claims.in_flight_pending_commits.get_mut(session_id) {
                deferred.dirty = true;
                deferred.retired_dispatches.extend(retired);
                None
            } else if tokio::runtime::Handle::try_current().is_ok() {
                self.send_acked_update_pending_with_retired(
                    session_id,
                    Self::durable_queue_snapshot(s),
                    s.drafts.clone(),
                    Vec::new(),
                    Vec::new(),
                    retired,
                    false,
                )
            } else {
                None
            }
        };
        self.wait_recovery_park_commit(session_id, cmid, ack_rx, command);
    }

    /// Which draft an echo of this prompt makes a duplicate: the new one, or the
    /// one that a client made of it before.
    fn note_lost_draft(
        &self,
        session_id: &str,
        s: &Session,
        cmid: &str,
        draft: &QueuedMessage,
        known: bool,
    ) {
        let of_client = |row: &&QueuedMessage| {
            let id = row.cmid.as_deref();
            id.and_then(|id| id.strip_prefix("recovery-")) == Some(cmid)
        };
        let kept = if known {
            s.drafts.iter().find(of_client)
        } else {
            Some(draft)
        };
        if let Some(kept) = kept {
            let made = super::super::lost_handoffs::Draft {
                id: kept.id.clone(),
                text: draft.text.clone(),
                content: draft.content.clone(),
            };
            let key = (session_id.to_owned(), cmid.to_owned());
            self.inner.lost_drafts.lock().entry(key).or_insert(made);
        }
    }

    fn wait_recovery_park_commit(
        &self,
        session_id: &str,
        cmid: Option<String>,
        ack_rx: Option<StoreAckRx>,
        command: Option<&str>,
    ) {
        if !self.has_store_writer() {
            self.finish_committed_recovery_park(session_id, cmid.as_deref());
            self.retire_handoff(session_id, command);
            return;
        }
        let command = command.map(str::to_owned);
        let hub = self.clone();
        let sid = session_id.to_owned();
        self.spawn_teardown_requeue(async move {
            let mut current_rx = ack_rx;
            for (attempt, delay_ms) in [0_u64, 25, 50, 100, 250, 500].into_iter().enumerate() {
                if current_rx.is_none() {
                    if attempt > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    if !hub.has_store_writer() {
                        break;
                    }
                    let _guard = hub.pending_commit_lock(&sid).await;
                    current_rx = hub.retry_recovery_park_write(&sid, cmid.as_deref());
                }
                let Some(rx) = current_rx.take() else {
                    continue;
                };
                match rx.await {
                    Ok(Ok(true)) => {
                        hub.finish_committed_recovery_park(&sid, cmid.as_deref());
                        // Until now a restart would have made the draft of the record.
                        hub.retire_handoff(&sid, command.as_deref());
                        return;
                    }
                    Ok(Ok(false)) => return,
                    Ok(Err(_)) | Err(_) => {}
                }
            }
            tracing::warn!(
                session_id = %sid,
                "recovery park durable commit did not succeed; retaining fenced draft without confirming client delivery"
            );
        });
    }

    fn confirm_recovery_park(&self, session_id: &str, cmid: &str) {
        // The original retry and its deterministic recovery-draft add may
        // race or miss a one-shot receipt. Both are now idempotently settled,
        // even if the only draft has cmid=None or was already activated.
        self.publish_pending_snapshot(session_id, &[cmid.to_owned(), format!("recovery-{cmid}")]);
    }

    fn retry_recovery_park_write(
        &self,
        session_id: &str,
        orig_cmid: Option<&str>,
    ) -> Option<StoreAckRx> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        if self
            .inner
            .notice_claims
            .lock()
            .in_flight_pending_commits
            .contains_key(session_id)
        {
            return None;
        }
        let mut retired = s.pending_retired_dispatches.clone();
        if let Some(cid) = orig_cmid
            && !retired.iter().any(|c| c == cid)
        {
            retired.push(cid.to_owned());
        }
        self.send_acked_update_pending_with_retired(
            session_id,
            Self::durable_queue_snapshot(s),
            s.drafts.clone(),
            Vec::new(),
            Vec::new(),
            retired,
            false,
        )
    }

    fn finish_committed_recovery_park(&self, session_id: &str, orig_cmid: Option<&str>) {
        let snapshot = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            if let Some(cid) = orig_cmid {
                s.pending_retired_dispatches.retain(|c| c != cid);
                if !s.committed_parked_cmids.iter().any(|c| c == cid) {
                    while s.committed_parked_cmids.len() >= 512 {
                        s.committed_parked_cmids.pop_front();
                    }
                    s.committed_parked_cmids.push_back(cid.to_owned());
                }
                if let Some(rec) = s.dispatched_origins.get_mut(cid) {
                    rec.undelivered_retired = true;
                }
            }
            (s.queue.clone(), s.drafts.clone())
        };
        if let Some(cid) = orig_cmid {
            self.confirm_recovery_park(session_id, cid);
        } else {
            self.broadcast_pending_snapshot(session_id, &snapshot.0, &snapshot.1);
        }
    }
}
