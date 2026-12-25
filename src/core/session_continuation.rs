//! A continuation remains beside its source in both sidebar orderings.
mod handoff_work;
mod transfer_helpers;
pub(in crate::core) use transfer_helpers::HandoffFences;
pub use transfer_helpers::{AdmittedQueuedConsume, CancelHandoffBegin, PendingTransferBegin};

use super::session_parent::RestoredMarks;
use super::{Hub, QueuedMessage, settings_keys};
use crate::session_folders::{FolderActor, defaults::DefaultKey};
use serde_json::json;
use transfer_helpers::{
    DRAFTS_NOT_READ, MOVED_COPY, append_dedup, draft_is_reserved, has_row_or_cmid,
    mark_dirty_if_diverged, plan_fork_draft_copies, plan_movable_drafts, plan_movable_queue,
    prepare_moved_draft, queue_row_is_non_movable, sessions_accept_pending_transfer,
    take_live_drafts_by_ids, take_live_queue_by_ids, waits_as_notice,
};

/// The marks in the title of a session that was made from another one.
pub const FORK: &str = "(fork)";
pub const COPY: &str = "(copy)";

/// The title of what is made from the session with this title.
#[must_use]
pub fn marked_title(source: &str, mark: &str) -> String {
    if source.ends_with(&format!(" {mark}")) {
        source.to_owned()
    } else {
        format!("{source} {mark}")
    }
}

impl Hub {
    pub fn continuation_folder(
        &self,
        source: &str,
        actor: &FolderActor,
    ) -> Result<Option<Option<String>>, String> {
        let source = self.session_info(source).ok_or("Source unavailable")?.meta;
        if !actor.sees_all && source.owner_user_id != actor.user_id {
            return Err("Invalid continuation ownership".into());
        }
        self.inner
            .folders
            .lock()
            .effective_folder(&source.id, actor, sidebar_project(&source))
    }

    /// The caller has admitted a new, fenced destination. All sidebar changes
    /// share the normal sync gate so a concurrent move cannot split the snapshot.
    pub fn place_continuation(
        &self,
        source: &str,
        destination: &str,
        inherit_settings: bool,
        actor: &FolderActor,
    ) -> Result<(), String> {
        let title =
            self.place_beside(source, destination, inherit_settings, actor, Beside::Source)?;
        self.set_setting(
            format!(
                "{}{destination}",
                super::settings_keys::SESSION_CONTINUED_FROM_PREFIX
            ),
            json!(source),
        );
        self.set_continued_from(destination, Some(source.to_owned()));
        self.rename_session(destination, title);
        Ok(())
    }

    /// Fence dispatch on `session_id` and peek its sole queued prompt without
    /// mutating durable queue state yet. Drop the guard to release the fence
    /// if the atomic DB commit fails; call [`Self::commit_cancel_handoff_memory`]
    /// once the DB transaction has committed.
    pub fn begin_cancel_handoff(
        &self,
        session_id: &str,
        cmid: &str,
    ) -> Option<(QueuedMessage, Vec<QueuedMessage>, HandoffCancelGuard)> {
        let (peeked, expected_queue) = {
            let mut sessions = self.inner.sessions.lock();
            let s = sessions.get_mut(session_id)?;
            let mut claims = self.inner.notice_claims.lock();
            if s.handoff_fences.blocks_dispatch()
                || s.in_flight
                || s.dispatch_pending.is_some()
                || s.queue.len() != 1
                || s.queue[0].cmid.as_deref() != Some(cmid)
                || claims.in_flight_pending_commits.contains_key(session_id)
            {
                return None;
            }
            s.handoff_fences.cancel_pending = true;
            claims.in_flight_pending_commits.insert(
                session_id.to_owned(),
                super::hub_managed_calls::DeferredPendingFlush::default(),
            );
            (s.queue[0].clone(), s.queue.clone())
        };
        Some((
            peeked,
            expected_queue,
            HandoffCancelGuard {
                hub: self.clone(),
                session_id: session_id.to_owned(),
                source_session_id: None,
                released: false,
            },
        ))
    }

    /// Apply an already-committed handoff cancellation in memory while still
    /// holding the pending-commit fence, publish the committed queue snapshot,
    /// and release the fence atomically so no delayed write-behind snapshot can
    /// restore the cancelled bootstrap prompt.
    pub fn commit_cancel_handoff_memory(
        &self,
        session_id: &str,
        cmid: &str,
        setting_key: String,
        setting_value: serde_json::Value,
        mut guard: HandoffCancelGuard,
    ) {
        self.remove_auth_parent(session_id);
        let snapshot = {
            let mut sessions = self.inner.sessions.lock();
            let before = super::session_parent::sidebar_roots(&sessions);
            {
                let mut settings = self.inner.settings.lock();
                settings.insert(setting_key, setting_value);
                settings.remove(&format!(
                    "{}{session_id}",
                    settings_keys::SESSION_CONTINUED_FROM_PREFIX
                ));
            }
            // The destination could have been deleted after SQL committed
            // cancellation but before this in-memory projection was reached.
            let forgot_purged = self
                .inner
                .purged_sidebar_continuations
                .lock()
                .remove(session_id)
                .is_some();
            let mut claims = self.inner.notice_claims.lock();
            let result = if let Some(s) = sessions.get_mut(session_id) {
                if let Some(pos) = s.queue.iter().position(|m| m.cmid.as_deref() == Some(cmid)) {
                    let removed = s.queue.remove(pos);
                    if s.editing.as_deref() == Some(removed.id.as_str()) {
                        s.editing = None;
                        s.editing_token = None;
                    }
                }
                let cleared_continued = s.meta.continued_from.take().is_some();
                s.handoff_fences.cancel_pending = false;
                let queue = s.queue.clone();
                let drafts = s.drafts.clone();
                self.finish_in_flight_pending_commit(session_id, s, &mut claims);
                Some((queue, drafts, cleared_continued))
            } else {
                claims.in_flight_pending_commits.remove(session_id);
                None
            };
            guard.released = true;
            drop(claims);
            if forgot_purged || result.as_ref().is_some_and(|(_, _, cleared)| *cleared) {
                self.reproject_sidebar_parents(&mut sessions, before, Some(session_id));
            }
            result
        };
        if let Some((queue, drafts, _)) = snapshot {
            self.broadcast_pending_snapshot(session_id, &queue, &drafts);
        }
        self.try_drain(session_id);
    }

    /// Take back a continuation's first message while it is the only queued
    /// prompt. `None` once it was dispatched, or while other work is queued.
    pub fn take_sole_queued(&self, session_id: &str, cmid: &str) -> Option<QueuedMessage> {
        let taken = {
            let mut sessions = self.inner.sessions.lock();
            let s = sessions.get_mut(session_id)?;
            if s.queue.len() != 1 || s.queue[0].cmid.as_deref() != Some(cmid) {
                return None;
            }
            if s.editing.as_deref() == Some(s.queue[0].id.as_str()) {
                s.editing = None;
            }
            s.queue.remove(0)
        };
        self.emit_pending(session_id);
        Some(taken)
    }

    /// Look up a non-reserved, non-withdrawing, non-runtime-notice queued
    /// message on `session_id` by row `id`.
    pub fn queued_message(&self, session_id: &str, id: &str) -> Option<QueuedMessage> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let claims = self.inner.notice_claims.lock();
        if s.steer_reservations.values().any(|r| r.row_id == id)
            || claims
                .withdrawing_row_ids
                .contains(&(session_id.to_owned(), id.to_owned()))
        {
            return None;
        }
        s.queue
            .iter()
            .find(|row| {
                row.id == id
                    && row.cmid.as_deref().is_none_or(|cmid| {
                        !s.in_flight_dispatch_cmids.contains(cmid)
                            && !crate::agent_model::is_runtime_ledger_notice_cmid(cmid)
                            && !claims
                                .withdrawing
                                .contains(&(session_id.to_owned(), cmid.to_owned()))
                    })
            })
            .cloned()
    }

    /// Whether `session_id` still has a queued runtime ledger completion notice.
    #[must_use]
    pub fn has_runtime_ledger_notice_queued(&self, session_id: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        (sessions.get(session_id)).is_some_and(|s| {
            self.has_in_queue(s, crate::agent_model::is_runtime_ledger_notice_cmid)
        })
    }

    /// Whether `session_id` has any non-reserved drafts eligible for transfer.
    #[must_use]
    pub fn has_movable_drafts(&self, session_id: &str) -> bool {
        let sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get(session_id) else {
            return false;
        };
        let claims = self.inner.notice_claims.lock();
        s.drafts
            .iter()
            .any(|draft| !draft_is_reserved(s, &claims, session_id, &draft.id))
    }

    /// Whether `session_id`'s queue is eligible for Cancel Switch: the
    /// bootstrap prompt (`cmid`) is still queued (not in-flight) and every
    /// other queued row belongs to `carried_queue_ids`.
    #[must_use]
    pub fn handoff_queue_cancellable(
        &self,
        session_id: &str,
        cmid: &str,
        carried_queue_ids: &[String],
    ) -> bool {
        let sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get(session_id) else {
            return false;
        };
        if s.in_flight || s.dispatch_pending.is_some() || s.handoff_fences.blocks_dispatch() {
            return false;
        }
        let claims = self.inner.notice_claims.lock();
        let mut saw_bootstrap = false;
        for row in &s.queue {
            if row.cmid.as_deref() == Some(cmid) {
                saw_bootstrap = true;
            } else if waits_as_notice(s, &claims, session_id, row) {
                // Controller notices go back through the handoff settlement.
            } else if !carried_queue_ids.iter().any(|id| id == &row.id) {
                return false;
            }
        }
        saw_bootstrap
    }

    /// Preview and fence an atomic Replace pending transfer from `source` to
    /// `destination`. Callers MUST hold `pending_commit_lock` on both sessions
    /// and flush the store barrier first. Drop the returned plan's guard on DB
    /// failure; call [`Self::commit_transfer_pending_memory`] once SQL commits.
    pub fn begin_transfer_pending_on_replace(
        &self,
        source: &str,
        destination: &str,
        consume: Option<&AdmittedQueuedConsume>,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> PendingTransferBegin {
        if self.pending_never_moves(source, destination) {
            return PendingTransferBegin::Ineligible;
        }
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let mut sessions = self.inner.sessions.lock();
        if !sessions_accept_pending_transfer(&sessions, source, destination, false) {
            return PendingTransferBegin::Ineligible;
        }
        let mut claims = self.inner.notice_claims.lock();
        let (Some(src), Some(dst)) = (sessions.get(source), sessions.get(destination)) else {
            return PendingTransferBegin::Ineligible;
        };
        if claims.in_flight_pending_commits.contains_key(source)
            || claims.in_flight_pending_commits.contains_key(destination)
            || src.handoff_fences.blocks_dispatch()
            || dst.handoff_fences.blocks_dispatch()
        {
            return PendingTransferBegin::Contended;
        }
        let (src_drafts, mut moved_drafts, moved_scheduled, planned_moved_draft_ids) =
            plan_movable_drafts(src, &claims, source, &mover);
        let (src_queue, consumed_from_queue, moved_q_to_q, moved_q_to_d) =
            plan_movable_queue(src, &claims, source, consume, &mover);

        let mut dst_drafts = dst.drafts.clone();
        append_dedup(&mut dst_drafts, &mut moved_drafts);
        let planned_moved_queue_to_drafts_ids: Vec<String> =
            moved_q_to_d.iter().map(|r| r.id.clone()).collect();
        let mut extra_drafts = moved_q_to_d;
        append_dedup(&mut dst_drafts, &mut extra_drafts);

        let mut dst_queue = dst.queue.clone();
        let planned_moved_queue_to_queue_ids: Vec<String> =
            moved_q_to_q.iter().map(|r| r.id.clone()).collect();
        let mut carried_queue_ids = Vec::with_capacity(moved_q_to_q.len());
        let mut to_append_queue = moved_q_to_q;
        for row in &to_append_queue {
            if !has_row_or_cmid(&dst_queue, row) {
                carried_queue_ids.push(row.id.clone());
            }
        }
        append_dedup(&mut dst_queue, &mut to_append_queue);

        let src_durable_queue = Self::durable_queue_with(src, &src_queue);
        let dst_durable_queue = Self::durable_queue_with(dst, &dst_queue);
        let has_changes = consumed_from_queue.is_some()
            || src_drafts.len() != src.drafts.len()
            || src_queue.len() != src.queue.len()
            || dst_drafts.len() != dst.drafts.len()
            || dst_queue.len() != dst.queue.len();
        if !has_changes {
            return PendingTransferBegin::NoChanges;
        }
        sessions
            .get_mut(source)
            .expect("verified source")
            .handoff_fences
            .transfer_pending = true;
        sessions
            .get_mut(destination)
            .expect("verified destination")
            .handoff_fences
            .transfer_pending = true;
        claims.in_flight_pending_commits.insert(
            source.to_owned(),
            super::hub_managed_calls::DeferredPendingFlush::default(),
        );
        claims.in_flight_pending_commits.insert(
            destination.to_owned(),
            super::hub_managed_calls::DeferredPendingFlush::default(),
        );
        PendingTransferBegin::Prepared(Box::new(PendingTransferPlan {
            from: source.to_owned(),
            to: destination.to_owned(),
            from_durable_queue: src_durable_queue,
            from_drafts: src_drafts,
            to_durable_queue: dst_durable_queue,
            to_drafts: dst_drafts,
            mover,
            consumed_from_queue,
            planned_moved_draft_ids,
            planned_moved_queue_to_queue_ids,
            planned_moved_queue_to_drafts_ids,
            planned_scheduled_ids: moved_scheduled.into_iter().map(|(id, _)| id).collect(),
            carried_queue_ids,
            end_from_explicit: true,
            guard: PendingTransferGuard {
                hub: self.clone(),
                from: source.to_owned(),
                to: destination.to_owned(),
                released: false,
            },
        }))
    }

    /// Preview and fence an idempotent draft restore from a (possibly already
    /// trashed) cancelled handoff `destination` back to `source`.
    pub fn begin_restore_drafts_on_cancel_replay(
        &self,
        destination: &str,
        source: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> PendingTransferBegin {
        if self.pending_never_moves(destination, source) {
            return PendingTransferBegin::Ineligible;
        }
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let mut sessions = self.inner.sessions.lock();
        if !sessions_accept_pending_transfer(&sessions, destination, source, true) {
            return PendingTransferBegin::Ineligible;
        }
        let mut claims = self.inner.notice_claims.lock();
        let (Some(dst), Some(src)) = (sessions.get(destination), sessions.get(source)) else {
            return PendingTransferBegin::Ineligible;
        };
        if claims.in_flight_pending_commits.contains_key(destination)
            || claims.in_flight_pending_commits.contains_key(source)
            || dst.handoff_fences.blocks_dispatch()
            || src.handoff_fences.blocks_dispatch()
        {
            return PendingTransferBegin::Contended;
        }
        let (dst_drafts, mut moved_drafts, moved_scheduled, planned_moved_draft_ids) =
            plan_movable_drafts(dst, &claims, destination, &mover);
        if moved_drafts.is_empty() {
            return PendingTransferBegin::NoChanges;
        }
        let mut src_drafts = src.drafts.clone();
        append_dedup(&mut src_drafts, &mut moved_drafts);
        let dst_durable_queue = Self::durable_queue_with(dst, &dst.queue);
        let src_durable_queue = Self::durable_queue_with(src, &src.queue);
        sessions
            .get_mut(destination)
            .expect("verified destination")
            .handoff_fences
            .transfer_pending = true;
        sessions
            .get_mut(source)
            .expect("verified source")
            .handoff_fences
            .transfer_pending = true;
        claims.in_flight_pending_commits.insert(
            destination.to_owned(),
            super::hub_managed_calls::DeferredPendingFlush::default(),
        );
        claims.in_flight_pending_commits.insert(
            source.to_owned(),
            super::hub_managed_calls::DeferredPendingFlush::default(),
        );
        PendingTransferBegin::Prepared(Box::new(PendingTransferPlan {
            from: destination.to_owned(),
            to: source.to_owned(),
            from_durable_queue: dst_durable_queue,
            from_drafts: dst_drafts,
            to_durable_queue: src_durable_queue,
            to_drafts: src_drafts,
            mover,
            consumed_from_queue: None,
            planned_moved_draft_ids,
            planned_moved_queue_to_queue_ids: Vec::new(),
            planned_moved_queue_to_drafts_ids: Vec::new(),
            planned_scheduled_ids: moved_scheduled.into_iter().map(|(id, _)| id).collect(),
            carried_queue_ids: Vec::new(),
            end_from_explicit: false,
            guard: PendingTransferGuard {
                hub: self.clone(),
                from: destination.to_owned(),
                to: source.to_owned(),
                released: false,
            },
        }))
    }

    /// Commit an already SQL-committed [`PendingTransferPlan`] as a live delta
    /// by row ID (preserving concurrent submits, requeues, drains, and edits),
    /// release fences, retarget scheduled draft timers, and return whether any
    /// merged live divergence was enqueued for write-behind persistence.
    pub fn commit_transfer_pending_memory(&self, mut plan: PendingTransferPlan) -> bool {
        let (from_snap, to_snap, armed_timers, cancelled_timers, needs_flush) = {
            let mut sessions = self.inner.sessions.lock();
            let mut claims = self.inner.notice_claims.lock();
            let mut live_moved_drafts = Vec::new();
            let mut live_moved_q_to_q = Vec::new();
            let mut live_moved_q_to_d = Vec::new();
            let mut armed_timers = Vec::new();
            let mut cancelled_timers = plan.planned_scheduled_ids.clone();
            let mut needs_flush = false;
            let from_snap = if let Some(from) = sessions.get_mut(&plan.from) {
                if plan.end_from_explicit {
                    from.end_explicit_intent();
                }
                let (d_moved, d_armed, d_cancel) = take_live_drafts_by_ids(
                    from,
                    &claims,
                    &plan.from,
                    &plan.planned_moved_draft_ids,
                    &plan.mover,
                );
                live_moved_drafts = d_moved;
                armed_timers = d_armed;
                for id in d_cancel {
                    if !cancelled_timers.contains(&id) {
                        cancelled_timers.push(id);
                    }
                }
                if let Some(admitted) = plan.consumed_from_queue.as_ref()
                    && let Some(pos) = from.queue.iter().position(|r| r.id == admitted.id)
                    && !queue_row_is_non_movable(from, &claims, &plan.from, &from.queue[pos])
                {
                    let live = from.queue.remove(pos);
                    if from.editing.as_deref() == Some(admitted.id.as_str()) {
                        from.editing = None;
                        from.editing_token = None;
                    }
                    if live.text != admitted.text || live.content != admitted.content {
                        let mut edited = prepare_moved_draft(live, &plan.mover);
                        edited.schedule = None;
                        live_moved_q_to_d.push(edited);
                    }
                }
                live_moved_q_to_q = take_live_queue_by_ids(
                    from,
                    &claims,
                    &plan.from,
                    &plan.planned_moved_queue_to_queue_ids,
                );
                for live in take_live_queue_by_ids(
                    from,
                    &claims,
                    &plan.from,
                    &plan.planned_moved_queue_to_drafts_ids,
                ) {
                    let mut parked = prepare_moved_draft(live, &plan.mover);
                    parked.schedule = None;
                    live_moved_q_to_d.push(parked);
                }
                from.handoff_fences.transfer_pending = false;
                let durable_q = Self::durable_queue_snapshot(from);
                needs_flush |= mark_dirty_if_diverged(
                    &mut claims,
                    &plan.from,
                    &durable_q,
                    &plan.from_durable_queue,
                    &from.drafts,
                    &plan.from_drafts,
                );
                self.finish_in_flight_pending_commit(&plan.from, from, &mut claims);
                Some((from.queue.clone(), from.drafts.clone()))
            } else {
                claims.in_flight_pending_commits.remove(&plan.from);
                None
            };
            let to_snap = if let Some(to) = sessions.get_mut(&plan.to) {
                append_dedup(&mut to.drafts, &mut live_moved_drafts);
                append_dedup(&mut to.drafts, &mut live_moved_q_to_d);
                append_dedup(&mut to.queue, &mut live_moved_q_to_q);
                to.handoff_fences.transfer_pending = false;
                let durable_q = Self::durable_queue_snapshot(to);
                needs_flush |= mark_dirty_if_diverged(
                    &mut claims,
                    &plan.to,
                    &durable_q,
                    &plan.to_durable_queue,
                    &to.drafts,
                    &plan.to_drafts,
                );
                self.finish_in_flight_pending_commit(&plan.to, to, &mut claims);
                Some((to.queue.clone(), to.drafts.clone()))
            } else {
                claims.in_flight_pending_commits.remove(&plan.to);
                None
            };
            plan.guard.released = true;
            (
                from_snap,
                to_snap,
                armed_timers,
                cancelled_timers,
                needs_flush,
            )
        };
        for draft_id in &cancelled_timers {
            self.cancel_draft_timer(&plan.from, draft_id);
        }
        for (draft_id, fire_at_ms) in &armed_timers {
            self.arm_draft_timer(&plan.to, draft_id, *fire_at_ms);
        }
        if let Some((q, d)) = from_snap {
            self.broadcast_pending_snapshot(&plan.from, &q, &d);
        }
        if let Some((q, d)) = to_snap {
            self.broadcast_pending_snapshot(&plan.to, &q, &d);
        }
        if !cancelled_timers.is_empty() || !armed_timers.is_empty() {
            self.broadcast_session(&plan.from);
            self.broadcast_session(&plan.to);
        }
        self.try_drain(&plan.to);
        self.try_drain(&plan.from);
        needs_flush
    }

    /// Preview and fence an atomic Cancel Switch that removes `destination`'s
    /// bootstrap prompt AND restores any remaining carried queued rows (subset
    /// of `carried_queue_ids`) and non-reserved drafts back to `source`.
    /// Explicitly allows `destination` to already be in Trash.
    pub fn begin_cancel_handoff_with_restore(
        &self,
        destination: &str,
        source: &str,
        cmid: &str,
        carried_queue_ids: &[String],
        caller: &crate::prompt_origin::RequestCaller,
    ) -> CancelHandoffBegin {
        if self.pending_never_moves(destination, source) {
            return CancelHandoffBegin::Refused;
        }
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let mut sessions = self.inner.sessions.lock();
        if !sessions_accept_pending_transfer(&sessions, destination, source, true) {
            return CancelHandoffBegin::Refused;
        }
        let mut claims = self.inner.notice_claims.lock();
        let (Some(dst), Some(src)) = (sessions.get(destination), sessions.get(source)) else {
            return CancelHandoffBegin::Refused;
        };
        if claims.in_flight_pending_commits.contains_key(destination)
            || claims.in_flight_pending_commits.contains_key(source)
            || dst.handoff_fences.blocks_dispatch()
            || src.handoff_fences.blocks_dispatch()
        {
            return CancelHandoffBegin::Contended;
        }
        if dst.in_flight || dst.dispatch_pending.is_some() {
            return CancelHandoffBegin::Refused;
        }
        let mut taken: Option<QueuedMessage> = None;
        let mut returned_queue = Vec::new();
        for row in &dst.queue {
            if row.cmid.as_deref() == Some(cmid) && taken.is_none() {
                taken = Some(row.clone());
            } else if carried_queue_ids.iter().any(|id| id == &row.id)
                && !queue_row_is_non_movable(dst, &claims, destination, row)
            {
                let mut cloned = row.clone();
                cloned.explicit = None;
                returned_queue.push(cloned);
            } else if !waits_as_notice(dst, &claims, destination, row) {
                return CancelHandoffBegin::Refused;
            }
        }
        let Some(taken) = taken else {
            return CancelHandoffBegin::Refused;
        };
        let returned_queue_ids: Vec<String> = returned_queue.iter().map(|r| r.id.clone()).collect();
        let (dest_next_drafts, mut returned_drafts, moved_scheduled, planned_moved_draft_ids) =
            plan_movable_drafts(dst, &claims, destination, &mover);
        let expected_dest_queue = dst.queue.clone();
        let expected_dest_drafts = dst.drafts.clone();

        let mut source_next_queue = src.queue.clone();
        append_dedup(&mut source_next_queue, &mut returned_queue);
        let source_durable_next_queue = Self::durable_queue_with(src, &source_next_queue);

        let mut source_next_drafts = src.drafts.clone();
        append_dedup(&mut source_next_drafts, &mut returned_drafts);

        sessions
            .get_mut(destination)
            .expect("verified destination")
            .handoff_fences
            .cancel_pending = true;
        sessions
            .get_mut(source)
            .expect("verified source")
            .handoff_fences
            .transfer_pending = true;
        claims.in_flight_pending_commits.insert(
            destination.to_owned(),
            super::hub_managed_calls::DeferredPendingFlush::default(),
        );
        claims.in_flight_pending_commits.insert(
            source.to_owned(),
            super::hub_managed_calls::DeferredPendingFlush::default(),
        );
        CancelHandoffBegin::Prepared(Box::new(HandoffCancelRestorePlan {
            destination: destination.to_owned(),
            source: source.to_owned(),
            taken,
            expected_dest_queue,
            expected_dest_drafts,
            dest_next_drafts,
            source_durable_next_queue,
            source_next_drafts,
            mover,
            returned_queue_ids,
            planned_moved_draft_ids,
            planned_scheduled_ids: moved_scheduled.into_iter().map(|(id, _)| id).collect(),
            guard: HandoffCancelGuard {
                hub: self.clone(),
                session_id: destination.to_owned(),
                source_session_id: Some(source.to_owned()),
                released: false,
            },
        }))
    }

    /// Commit an already SQL-committed [`HandoffCancelRestorePlan`] as a live
    /// delta by row ID, release fences, retarget scheduled draft timers, and
    /// return whether any merged live divergence needs a store flush.
    pub fn commit_cancel_handoff_memory_with_restore(
        &self,
        mut plan: HandoffCancelRestorePlan,
        setting_key: String,
        setting_value: serde_json::Value,
    ) -> bool {
        self.remove_auth_parent(&plan.destination);
        let (dest_snap, source_snap, armed_timers, cancelled_timers, needs_flush) = {
            let mut sessions = self.inner.sessions.lock();
            let before = super::session_parent::sidebar_roots(&sessions);
            {
                let mut settings = self.inner.settings.lock();
                settings.insert(setting_key, setting_value);
                settings.remove(&format!(
                    "{}{}",
                    settings_keys::SESSION_CONTINUED_FROM_PREFIX,
                    plan.destination
                ));
            }
            let forgot_purged = self
                .inner
                .purged_sidebar_continuations
                .lock()
                .remove(&plan.destination)
                .is_some();
            let mut claims = self.inner.notice_claims.lock();
            let mut live_returned_queue = Vec::new();
            let mut live_returned_drafts = Vec::new();
            let mut armed_timers = Vec::new();
            let mut cancelled_timers = plan.planned_scheduled_ids.clone();
            let mut needs_flush = false;
            let dest_snap = if let Some(dst) = sessions.get_mut(&plan.destination) {
                dst.end_explicit_intent();
                if let Some(pos) = dst.queue.iter().position(|r| r.id == plan.taken.id) {
                    dst.queue.remove(pos);
                    if dst.editing.as_deref() == Some(plan.taken.id.as_str()) {
                        dst.editing = None;
                        dst.editing_token = None;
                    }
                }
                live_returned_queue = take_live_queue_by_ids(
                    dst,
                    &claims,
                    &plan.destination,
                    &plan.returned_queue_ids,
                );
                let (d_moved, d_armed, d_cancel) = take_live_drafts_by_ids(
                    dst,
                    &claims,
                    &plan.destination,
                    &plan.planned_moved_draft_ids,
                    &plan.mover,
                );
                live_returned_drafts = d_moved;
                armed_timers = d_armed;
                for id in d_cancel {
                    if !cancelled_timers.contains(&id) {
                        cancelled_timers.push(id);
                    }
                }
                let cleared_continued = dst.meta.continued_from.take().is_some();
                dst.handoff_fences.cancel_pending = false;
                let durable_q = Self::durable_queue_snapshot(dst);
                needs_flush |= mark_dirty_if_diverged(
                    &mut claims,
                    &plan.destination,
                    &durable_q,
                    &[],
                    &dst.drafts,
                    &plan.dest_next_drafts,
                );
                self.finish_in_flight_pending_commit(&plan.destination, dst, &mut claims);
                Some((dst.queue.clone(), dst.drafts.clone(), cleared_continued))
            } else {
                claims.in_flight_pending_commits.remove(&plan.destination);
                None
            };
            let source_snap = if let Some(src) = sessions.get_mut(&plan.source) {
                append_dedup(&mut src.queue, &mut live_returned_queue);
                append_dedup(&mut src.drafts, &mut live_returned_drafts);
                src.handoff_fences.transfer_pending = false;
                let durable_q = Self::durable_queue_snapshot(src);
                needs_flush |= mark_dirty_if_diverged(
                    &mut claims,
                    &plan.source,
                    &durable_q,
                    &plan.source_durable_next_queue,
                    &src.drafts,
                    &plan.source_next_drafts,
                );
                self.finish_in_flight_pending_commit(&plan.source, src, &mut claims);
                Some((src.queue.clone(), src.drafts.clone()))
            } else {
                claims.in_flight_pending_commits.remove(&plan.source);
                None
            };
            plan.guard.released = true;
            drop(claims);
            if forgot_purged || dest_snap.as_ref().is_some_and(|(_, _, cleared)| *cleared) {
                self.reproject_sidebar_parents(&mut sessions, before, Some(&plan.destination));
            }
            (
                dest_snap,
                source_snap,
                armed_timers,
                cancelled_timers,
                needs_flush,
            )
        };
        for draft_id in &cancelled_timers {
            self.cancel_draft_timer(&plan.destination, draft_id);
        }
        for (draft_id, fire_at_ms) in &armed_timers {
            self.arm_draft_timer(&plan.source, draft_id, *fire_at_ms);
        }
        if let Some((q, d, _)) = dest_snap {
            self.broadcast_pending_snapshot(&plan.destination, &q, &d);
        }
        if let Some((q, d)) = source_snap {
            self.broadcast_pending_snapshot(&plan.source, &q, &d);
        }
        if !cancelled_timers.is_empty() || !armed_timers.is_empty() {
            self.broadcast_session(&plan.destination);
            self.broadcast_session(&plan.source);
        }
        self.try_drain(&plan.destination);
        self.try_drain(&plan.source);
        needs_flush
    }

    /// Copy non-reserved, non-recovery server drafts from `source` to a newly
    /// forked `destination` without transferring scheduled timers or live queue
    /// items. Deterministic per-source `cmid` keys make setup retries idempotent.
    /// The source may belong to an actor.
    ///
    /// # Errors
    /// An actor has the drafts of one of them, and they cannot be read or
    /// written here. Nothing was copied, and the copying can be repeated.
    pub fn copy_drafts_for_fork(
        &self,
        source: &str,
        destination: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> Result<usize, String> {
        if source == destination || self.is_managed_child(destination) {
            return Ok(0);
        }
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let added = {
            let mut sessions = self.inner.sessions.lock();
            if !sessions_accept_pending_transfer(&sessions, source, destination, false) {
                return Ok(0);
            }
            let copies = self.fork_drafts(&sessions, source, &mover)?;
            if copies.is_empty() {
                return Ok(0);
            }
            if self.actor_has_rows(destination) {
                // The copy moved meanwhile. It has them, or it gets none.
                let (_, has) = self.actor_rows(destination).ok_or(DRAFTS_NOT_READ)?;
                let all = copies.iter().all(|copy| has_row_or_cmid(&has, copy));
                return if all { Ok(0) } else { Err(MOVED_COPY.into()) };
            }
            let Some(dst) = sessions.get_mut(destination) else {
                return Ok(0);
            };
            let mut count = 0usize;
            for copy in copies {
                if !has_row_or_cmid(&dst.drafts, &copy) {
                    dst.drafts.push(copy);
                    count += 1;
                }
            }
            count
        };
        if added > 0 {
            self.emit_pending(destination);
        }
        Ok(added)
    }

    /// The drafts that a fork of `source` begins with, if its actor gets them right
    /// away. [`Self::copy_drafts_for_fork`] then finds them there.
    ///
    /// # Errors
    /// An actor has them, and they cannot be read.
    pub fn drafts_for_fork(
        &self,
        source: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) -> Result<Vec<QueuedMessage>, String> {
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        self.fork_drafts(&self.inner.sessions.lock(), source, &mover)
    }

    fn fork_drafts(
        &self,
        sessions: &std::collections::HashMap<String, super::Session>,
        source: &str,
        mover: &crate::prompt_origin::DeliveryOrigin,
    ) -> Result<Vec<QueuedMessage>, String> {
        let drafts = if self.actor_has_rows(source) {
            (self.actor_drafts_for_fork(source)).ok_or(DRAFTS_NOT_READ)?
        } else {
            let claims = self.inner.notice_claims.lock();
            let Some(src) = sessions.get(source) else {
                return Ok(Vec::new());
            };
            let free = |it: &&QueuedMessage| !draft_is_reserved(src, &claims, source, &it.id);
            src.drafts.iter().filter(free).cloned().collect()
        };
        Ok(plan_fork_draft_copies(drafts, source, mover, || {
            self.next_qid()
        }))
    }

    /// Place an admitted fork beside its source, like a continuation, under
    /// the source title marked as a fork.
    pub fn place_fork(
        &self,
        source: &str,
        destination: &str,
        actor: &FolderActor,
    ) -> Result<(), String> {
        let title = self.place_beside(source, destination, true, actor, Beside::Source)?;
        self.rename_session(destination, marked_title(&title, FORK));
        Ok(())
    }

    /// Place an admitted copy (a new agent that reads its source as linked
    /// context) beside its source, under the source title marked as a copy.
    /// Unlike a continuation the source stays the active conversation.
    pub fn place_copy(
        &self,
        source: &str,
        destination: &str,
        actor: &FolderActor,
    ) -> Result<(), String> {
        let title = self.place_beside(source, destination, true, actor, Beside::Source)?;
        self.rename_session(destination, marked_title(&title, COPY));
        Ok(())
    }

    /// An agent-spawned session, filed beside its creator the way a fork is:
    /// the creator's folder and both sidebar orders, never its settings. A
    /// creator's spawns keep their creation order, each after the previous one.
    /// Returns whether the session moved; `false` leaves it where it was
    /// created, as when the creator is in Trash or gone.
    ///
    /// # Errors
    /// Another owner's creator, or a folder the actor cannot change. Nothing is
    /// recorded in that case; the session stays where it was created.
    pub fn place_spawned(
        &self,
        creator: &str,
        spawned: &str,
        actor: &FolderActor,
    ) -> Result<bool, String> {
        // Trash takes the same gate, so a creator cannot be trashed after this
        // check and before the move.
        let _guard = self.inner.sync_apply_gate.lock();
        let Some(info) = self.session_info(creator) else {
            return Ok(false);
        };
        if info.meta.trashed_at_ms.is_some() || info.meta.closing {
            return Ok(false);
        }
        if self.lifts_language_server_ban(&info.meta, spawned) {
            return Ok(false);
        }
        self.place_beside_locked(creator, spawned, false, actor, Beside::Spawn)?;
        Ok(true)
    }

    /// Folder, both sidebar orders and the review directory; returns the
    /// source title.
    fn place_beside(
        &self,
        source: &str,
        destination: &str,
        inherit_settings: bool,
        actor: &FolderActor,
        mode: Beside,
    ) -> Result<String, String> {
        let _guard = self.inner.sync_apply_gate.lock();
        self.place_beside_locked(source, destination, inherit_settings, actor, mode)
    }

    /// [`Self::place_beside`] for a caller already holding the sync gate.
    fn place_beside_locked(
        &self,
        source: &str,
        destination: &str,
        inherit_settings: bool,
        actor: &FolderActor,
        mode: Beside,
    ) -> Result<String, String> {
        let source_meta = self.session_info(source).ok_or("Source unavailable")?.meta;
        let target = self
            .session_info(destination)
            .ok_or("Destination unavailable")?
            .meta;
        if source == destination
            || source_meta.owner_user_id != target.owner_user_id
            || source_meta.closing
            || target.closing
            || source_meta.system
            || target.system
        {
            return Err("Invalid continuation ownership".into());
        }
        let mut folder = self.continuation_folder(source, actor)?;
        if folder.is_none() && mode == Beside::Spawn && self.files_by_project(destination, actor) {
            // A creator at the top level keeps its spawn there, even when the
            // spawn's own project is bound to a folder that would claim it.
            folder = Some(None);
        }
        if let Some(folder) = folder {
            self.sync_apply_as_locked(
                actor,
                "folders",
                format!("continuation-folder:{destination}"),
                "place",
                &json!({"session_ids":[destination], "folder":folder}),
            )?;
        }

        // The session wire order is oldest-first; both Web sidebars reverse it.
        // Mixed workspace order already uses display order. Work in display order
        // throughout so filling in unranked rows never reverses the user's list.
        let mut display_order: Vec<_> = self.inner.order.lock().iter().rev().cloned().collect();
        // `display_order` is a copy: no order lock is held while settings are read.
        // Rows hidden from the sidebar (deleted or in Trash) never break the
        // creator's run: the workspace order keeps their keys. Spawns are
        // ordered by creation, not by the order they happen to be filed in.
        let spawned = |id: &str| {
            mode == Beside::Spawn
                && (self.hidden(id)
                    || (self.spawned_from(id).as_deref() == Some(source)
                        && self
                            .inner
                            .sessions
                            .lock()
                            .get(id)
                            .is_some_and(|session| created_before(&session.meta, &target))))
        };
        insert_after(&mut display_order, source, destination, &spawned);
        let order: Vec<_> = display_order.iter().rev().cloned().collect();
        self.sync_apply_as_locked(
            actor,
            "order",
            format!("continuation-order:{destination}"),
            "reorder",
            &json!({"order":order}),
        )?;

        let owner = actor.user_id.as_deref().unwrap_or_default();
        let previous = self
            .inner
            .workspace_orders
            .lock()
            .get(owner)
            .cloned()
            .unwrap_or_default();
        // Unranked rows lead in the sidebar. Materialize unranked sessions in
        // their existing order before the explicit order, retaining every draft.
        // Unranked drafts remain unranked and therefore still lead this list.
        let ranked: std::collections::HashSet<_> = previous.iter().map(String::as_str).collect();
        let owned: std::collections::HashSet<_> = self
            .inner
            .sessions
            .lock()
            .iter()
            .filter(|(_, session)| session.meta.owner_user_id == actor.user_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut mixed: Vec<_> = display_order
            .iter()
            .filter(|id| owned.contains(*id))
            .map(|id| format!("session:{id}"))
            .filter(|key| !ranked.contains(key.as_str()))
            .collect();
        mixed.extend(previous);
        insert_after(
            &mut mixed,
            &format!("session:{source}"),
            &format!("session:{destination}"),
            &|key| key.strip_prefix("session:").is_some_and(spawned),
        );
        self.sync_apply_as_locked(
            actor,
            "workspace-order",
            format!("continuation-workspace:{destination}"),
            "reorder",
            &json!({"order":mixed}),
        )?;
        if inherit_settings {
            self.inherit_review_state_locked(source, destination, actor)?;
        }
        if mode == Beside::Spawn {
            // Inside the gate, so a concurrent spawn sees this one in its run.
            self.set_setting(
                format!(
                    "{}{destination}",
                    settings_keys::SESSION_SPAWNED_FROM_PREFIX
                ),
                json!(source),
            );
        }
        Ok(source_meta.title)
    }

    /// Copy review directory, comparison target, and extra bound code contexts
    /// from `source` to `destination`, remapping self-worktree references so the
    /// new session browses its own files rather than the source's.
    fn inherit_review_state_locked(
        &self,
        source: &str,
        destination: &str,
        actor: &FolderActor,
    ) -> Result<(), String> {
        let review = self.sync_value(&format!("mobile-review:{source}"));
        let own = format!("session::{source}");
        let dest_own = format!("session::{destination}");
        let state_key = format!("mobile-review:{destination}");
        let mut ops: Vec<(String, &'static str, serde_json::Value, bool)> = Vec::new();
        if let Some(directory) = review.get("directory").map(|directory| {
            if directory.as_str() == Some(own.as_str()) {
                serde_json::json!(dest_own)
            } else {
                directory.clone()
            }
        }) {
            ops.push((
                format!("continuation-review:{destination}"),
                "setDirectory",
                json!({"directory": directory}),
                true,
            ));
        }
        if let Some(comparison) = review.get("comparison").and_then(serde_json::Value::as_str) {
            ops.push((
                format!("continuation-review-comparison:{destination}"),
                "setComparison",
                json!({"comparison": comparison}),
                false,
            ));
        }
        if let Some(bindings) = review.get("bindings").and_then(serde_json::Value::as_array) {
            for (idx, binding) in bindings.iter().enumerate() {
                if let Some(raw) = binding.as_str() {
                    let remapped = if raw == own { dest_own.as_str() } else { raw };
                    ops.push((
                        format!("continuation-review-bind:{destination}:{idx}"),
                        "bind",
                        json!({"context": remapped}),
                        false,
                    ));
                }
            }
        }
        for (op_id, action, args, required) in ops {
            let res = self.sync_apply_as_locked(actor, &state_key, op_id, action, &args);
            if required {
                res?;
            }
        }
        Ok(())
    }

    /// Whether filing `spawned` in the creator's folder would lift a
    /// `language_servers: off` policy that the folder it is filed in now applies
    /// (Review reads the session's folder live). An agent's implicit placement
    /// never widens that trust; only an explicit move by its owner does.
    fn lifts_language_server_ban(&self, creator: &super::SessionMeta, spawned: &str) -> bool {
        let Some(spawned) = self.session_info(spawned).map(|info| info.meta) else {
            return false;
        };
        let actor = FolderActor {
            user_id: spawned.owner_user_id.clone(),
            sees_all: false,
        };
        let folders = self.inner.folders.lock();
        let off = |meta: &super::SessionMeta| {
            folders
                .display_folder(&actor, &meta.id, sidebar_project(meta))
                .is_some_and(|folder| {
                    folders
                        .resolve_defaults(&actor, &folder)
                        .is_ok_and(|resolved| {
                            matches!(
                                resolved.values.get(&DefaultKey::LanguageServers),
                                Some(Some(value)) if value == "off"
                            )
                        })
                })
        };
        off(&spawned) && !off(creator)
    }

    /// Whether the sidebar shows no row for the session: it is deleted or in
    /// Trash.
    fn hidden(&self, session: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session)
            .is_none_or(|session| session.meta.trashed_at_ms.is_some())
    }

    /// The creator a session was filed beside as a spawn, if any.
    fn spawned_from(&self, session: &str) -> Option<String> {
        self.setting(&format!(
            "{}{session}",
            settings_keys::SESSION_SPAWNED_FROM_PREFIX
        ))?
        .as_str()
        .map(str::to_owned)
    }

    /// Whether the sidebar would file the session into a folder bound to its
    /// project while it has no explicit placement.
    fn files_by_project(&self, session: &str, actor: &FolderActor) -> bool {
        let Some(info) = self.session_info(session) else {
            return false;
        };
        self.inner
            .folders
            .lock()
            .display_folder(actor, session, sidebar_project(&info.meta))
            .is_some()
    }
}

/// Where a session is filed relative to the one it belongs beside.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Beside {
    /// Immediately after its source: a continuation, fork or copy.
    Source,
    /// After the creator's earlier spawns, so those keep their creation order.
    Spawn,
}

/// Match sessionProjectLabel in the Web sidebar, including legacy checkouts.
pub(super) fn sidebar_project(meta: &super::SessionMeta) -> Option<&str> {
    meta.workspace_name
        .as_deref()
        .into_iter()
        .chain(meta.workspace_id.as_deref())
        .map(str::trim)
        .find(|value| !value.is_empty())
        .or_else(|| {
            meta.workspace_source_path
                .as_deref()
                .into_iter()
                .chain(Some(meta.cwd.as_str()))
                .filter_map(|path| path.split_once("/columbus/projects/"))
                .filter_map(|(_, path)| path.split('/').next())
                .find(|value| !value.is_empty())
        })
}

impl Hub {
    /// Project persisted continuation marks after settings and sessions load.
    /// Every mark is in place before a session that its owner keeps working in
    /// runs what its fence held. An unreadable mark holds only the source that
    /// an accepted receipt names for it. Without a receipt it holds nothing, as
    /// no mark fences a session that its owner keeps working in.
    pub fn restore_continuations(&self) {
        let sessions = self.session_list();
        let key = |id: &str| format!("{}{id}", settings_keys::SESSION_CONTINUED_FROM_PREFIX);
        // Continuations created before the mark existed are named by their
        // source's accepted send receipt. Record them once, so a later send
        // from that source cannot erase the relationship.
        let mut accepted = Vec::new();
        for source in &sessions {
            let Some(delivery) = crate::session_context::read(self, &source.id)
                .ok()
                .and_then(|context| context.delivery)
                .filter(|delivery| {
                    delivery.state == "accepted" && delivery.session_id != source.id
                })
            else {
                continue;
            };
            // A handoff taken back is recorded on its destination first.
            let cancelled = crate::session_context::read(self, &delivery.session_id)
                .ok()
                .and_then(|context| context.delivery)
                .is_some_and(|receipt| {
                    receipt.state == "cancelled" && receipt.session_id == delivery.session_id
                });
            if cancelled {
                continue;
            }
            if sessions.iter().any(|meta| meta.id == delivery.session_id)
                && self.setting(&key(&delivery.session_id)).is_none()
            {
                self.set_setting(key(&delivery.session_id), json!(source.id));
            }
            accepted.push((delivery.session_id, source.id.as_str()));
        }
        let mut marks = Vec::with_capacity(sessions.len());
        let mut held = Vec::new();
        for meta in &sessions {
            let mut mark = RestoredMarks::new(&meta.id);
            let cancelled = crate::session_context::read(self, &meta.id)
                .ok()
                .and_then(|context| context.delivery)
                .is_some_and(|receipt| {
                    receipt.state == "cancelled" && receipt.session_id == meta.id
                });
            match self.setting(&key(&meta.id)) {
                None | Some(serde_json::Value::Null) => {}
                Some(serde_json::Value::String(_)) if cancelled => {
                    self.set_setting(key(&meta.id), serde_json::Value::Null);
                    mark.continued_from = Some(None);
                }
                Some(serde_json::Value::String(source)) => {
                    mark.continued_from = Some(Some(source));
                }
                Some(_) => {
                    let sources: Vec<&str> = accepted
                        .iter()
                        .filter(|(destination, _)| *destination == meta.id)
                        .map(|(_, source)| *source)
                        .collect();
                    tracing::error!(session = %meta.id, held = ?sources, "unreadable continuation mark");
                    held.extend(sources);
                }
            }
            mark.handoff_resumed = self.setting(&resumed_key(&meta.id)) == Some(json!(true));
            marks.push(mark);
        }
        let resumed = self.place_restored_marks(marks);
        self.restore_sidebar_parents(&[]);
        for id in resumed {
            if !held.contains(&id.as_str()) {
                self.resume_handoff_held_work(&id);
            }
        }
    }

    /// Keep working in a handed-off source beside its continuation, or (on a
    /// new handoff from it) return it to history. Only the Web reads this:
    /// the session API never refused writes to a source.
    pub fn set_handoff_resumed(&self, session_id: &str, resumed: bool) {
        if self.session_info(session_id).is_none() {
            return;
        }
        let key = resumed_key(session_id);
        if resumed {
            self.set_setting(key, json!(true));
        } else if self.setting(&key).is_some() {
            self.set_setting(key, serde_json::Value::Null);
        }
        self.project_handoff_resumed(session_id, resumed);
    }

    fn project_handoff_resumed(&self, session_id: &str, resumed: bool) {
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return;
            };
            if session.meta.handoff_resumed == resumed {
                return;
            }
            session.meta.handoff_resumed = resumed;
        }
        self.refresh_handoffs(Some(session_id));
    }
}

fn resumed_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        settings_keys::SESSION_HANDOFF_RESUMED_PREFIX
    )
}

/// Compare creation metadata, not the opaque IDs. Equal timestamp readings
/// (legacy storage could round to whole seconds) keep already-filed spawns
/// ahead of the new placement. An older projection without a stamp precedes
/// a stamped one; if both lack stamps, retain the legacy counter ordering.
fn created_before(earlier: &super::SessionMeta, later: &super::SessionMeta) -> bool {
    match (earlier.created_at_ms, later.created_at_ms) {
        (Some(earlier), Some(later)) => earlier <= later,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (None, None) => {
            let number = |id: &str| id.strip_prefix("sess-")?.parse::<u64>().ok();
            match (number(&earlier.id), number(&later.id)) {
                (Some(earlier), Some(later)) => earlier < later,
                _ => true,
            }
        }
    }
}

/// Move `destination` right after `source` and the run of `follows` rows
/// that already trails it.
fn insert_after(
    order: &mut Vec<String>,
    source: &str,
    destination: &str,
    follows: &dyn Fn(&str) -> bool,
) {
    order.retain(|id| id != destination);
    let mut at = order
        .iter()
        .position(|id| id == source)
        .map_or(order.len(), |index| index + 1);
    while order.get(at).is_some_and(|id| follows(id)) {
        at += 1;
    }
    order.insert(at, destination.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{SessionOrigin, SessionRegistration};

    fn session(hub: &Hub, id: &str, owner: &str) {
        hub.create_session(SessionRegistration {
            id: id.into(),
            provider: "claude-code".into(),
            provider_account_id: Default::default(),
            provider_version: "fixture".into(),
            provider_generation_digest: "fixture".into(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: Some("acme".into()),
            workspace_name: Some("acme".into()),
            workspace_source_path: None,
            execution_binding: None,
            cwd: format!("/worktrees/{id}"),
            title: format!("Task {id}"),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(owner.into()),
            owner_username: None,
        });
    }

    #[test]
    fn continuation_stays_next_to_its_source_and_preserves_other_rows_and_runtime() {
        let hub = Hub::new();
        for id in ["source", "other", "target", "unranked", "unranked-new"] {
            session(&hub, id, "me");
        }
        session(&hub, "foreign", "them");
        let actor = FolderActor {
            user_id: Some("me".into()),
            sees_all: false,
        };
        hub.sync_apply_as(
            &actor,
            "folders",
            "create".into(),
            "create",
            &json!({"id":"brazil","name":"Brazil 2P"}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "folders",
            "place".into(),
            "place",
            &json!({"session_ids":["source"],"folder":"brazil"}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "order",
            "order".into(),
            "reorder",
            &json!({"order":["unranked","source","foreign","other","unranked-new","target"]}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "workspace-order",
            "mixed".into(),
            "reorder",
            &json!({"order":["session:source","draft:notes","session:other"]}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "mobile-review:source",
            "directory".into(),
            "setDirectory",
            &json!({"directory":"project"}),
        )
        .unwrap();
        hub.set_paused("source", true);
        let original = serde_json::to_value(hub.session_info("source").unwrap()).unwrap();
        let target_cwd = hub.session_info("target").unwrap().meta.cwd;
        hub.place_continuation("source", "target", true, &actor)
            .unwrap();
        assert_eq!(hub.sync_value("folders")["placement"]["target"], "brazil");
        assert_eq!(
            hub.sync_value("order"),
            json!([
                "unranked",
                "target",
                "source",
                "foreign",
                "other",
                "unranked-new"
            ])
        );
        assert_eq!(
            hub.sync_value("workspace-order")["me"],
            json!([
                "session:unranked-new",
                "session:unranked",
                "session:source",
                "session:target",
                "draft:notes",
                "session:other"
            ])
        );
        assert_eq!(
            hub.sync_value("mobile-review:target")["directory"],
            "project"
        );
        let target = hub.session_info("target").unwrap();
        assert_eq!(target.meta.title, "Task source");
        assert_eq!(target.meta.cwd, target_cwd);
        assert!(!target.meta.paused);
        assert!(target.meta.agent_session_id.is_none());
        assert_eq!(
            serde_json::to_value(hub.session_info("source").unwrap()).unwrap(),
            original
        );
        let before = hub.sync_value("folders");
        assert!(
            hub.place_continuation("foreign", "target", true, &actor)
                .is_err()
        );
        assert_eq!(hub.sync_value("folders"), before);
    }

    #[test]
    fn a_self_referencing_browse_directory_follows_the_new_worktree() {
        let hub = Hub::new();
        for id in ["source", "target", "pinned", "third", "next"] {
            session(&hub, id, "me");
        }
        let actor = FolderActor {
            user_id: Some("me".into()),
            sees_all: false,
        };
        for (source, directory) in [("source", "session::source"), ("pinned", "session::third")] {
            hub.sync_apply_as(
                &actor,
                &format!("mobile-review:{source}"),
                "directory".into(),
                "setDirectory",
                &json!({ "directory": directory }),
            )
            .unwrap();
        }
        hub.place_continuation("source", "target", true, &actor)
            .unwrap();
        assert_eq!(
            hub.sync_value("mobile-review:target")["directory"],
            "session::target"
        );
        assert_eq!(
            hub.session_info("target")
                .unwrap()
                .meta
                .continued_from
                .as_deref(),
            Some("source")
        );
        // The mark is a persisted setting, projected again after a restart.
        let key = format!(
            "{}target",
            super::super::settings_keys::SESSION_CONTINUED_FROM_PREFIX
        );
        let restored = Hub::new();
        session(&restored, "target", "me");
        restored.load_settings(vec![(key.clone(), hub.setting(&key).unwrap())]);
        restored.restore_continuations();
        assert_eq!(
            restored
                .session_info("target")
                .unwrap()
                .meta
                .continued_from
                .as_deref(),
            Some("source")
        );
        // An explicit choice of another session remains that choice.
        hub.place_continuation("pinned", "next", true, &actor)
            .unwrap();
        assert_eq!(
            hub.sync_value("mobile-review:next")["directory"],
            "session::third"
        );
    }

    #[test]
    fn earlier_continuations_are_marked_from_their_source_receipt() {
        let hub = Hub::new();
        for id in ["source", "target", "linked"] {
            session(&hub, id, "me");
        }
        let receipt = |session: &str| {
            json!({"revision": 3, "applied_revision": 3, "delivery": {
                "operation": "op", "fingerprint": "", "session_id": session,
                "state": "accepted"}})
        };
        hub.load_settings(vec![
            (crate::session_context::key("source"), receipt("target")),
            // Linking context to the same agent is not a continuation.
            (crate::session_context::key("linked"), receipt("linked")),
        ]);
        hub.restore_continuations();
        let mark = |id: &str| hub.session_info(id).unwrap().meta.continued_from;
        assert_eq!(mark("target").as_deref(), Some("source"));
        assert_eq!(mark("linked"), None);
        assert_eq!(mark("source"), None);
        // The recorded mark survives a later send from the same source.
        hub.load_settings(vec![(
            crate::session_context::key("source"),
            receipt("source"),
        )]);
        hub.restore_continuations();
        assert_eq!(mark("target").as_deref(), Some("source"));
    }

    #[test]
    fn a_kept_source_is_restored_and_a_new_handoff_returns_it_to_history() {
        let hub = Hub::new();
        session(&hub, "source", "me");
        let resumed = |hub: &Hub| hub.session_info("source").unwrap().meta.handoff_resumed;
        hub.set_handoff_resumed("source", true);
        assert!(resumed(&hub));
        let key = format!("{}source", settings_keys::SESSION_HANDOFF_RESUMED_PREFIX);
        assert_eq!(hub.setting(&key), Some(json!(true)));

        // A restart projects the persisted choice again.
        let restarted = Hub::new();
        session(&restarted, "source", "me");
        restarted.load_settings(vec![(key.clone(), json!(true))]);
        restarted.restore_continuations();
        assert!(resumed(&restarted));

        // Deleting the session purges the choice with it.
        restarted.set_handoff_resumed("source", true);
        restarted.delete_session("source");
        assert_eq!(restarted.setting(&key), None);
        session(&restarted, "source", "me");

        restarted.set_handoff_resumed("source", false);
        assert!(!resumed(&restarted));
        assert_eq!(restarted.setting(&key), None);
        // Unknown sessions leave no record behind.
        restarted.set_handoff_resumed("missing", true);
        assert_eq!(
            restarted.setting(&format!(
                "{}missing",
                settings_keys::SESSION_HANDOFF_RESUMED_PREFIX
            )),
            None
        );
    }

    #[test]
    fn project_bound_folder_and_explicit_global_survive_new_agent_creation() {
        let hub = Hub::new();
        for id in ["source", "target", "second"] {
            session(&hub, id, "me");
        }
        // Old sessions can still auto-file by their stable checkout path.
        {
            let mut sessions = hub.inner.sessions.lock();
            let meta = &mut sessions.get_mut("source").unwrap().meta;
            meta.workspace_name = Some(" ".into());
            meta.workspace_id = None;
            meta.cwd = "/home/owner/columbus/projects/acme".into();
        }
        let actor = FolderActor {
            user_id: Some("me".into()),
            sees_all: false,
        };
        hub.sync_apply_as(
            &actor,
            "folders",
            "create".into(),
            "create",
            &json!({"id":"acme-folder","name":"Acme","project":"acme"}),
        )
        .unwrap();
        hub.place_continuation("source", "target", false, &actor)
            .unwrap();
        assert_eq!(
            hub.sync_value("workspace-order")["me"],
            json!(["session:second", "session:source", "session:target"])
        );
        assert_eq!(
            hub.sync_value("folders")["placement"]["target"],
            "acme-folder"
        );
        hub.sync_apply_as(
            &actor,
            "folders",
            "global".into(),
            "place",
            &json!({"session_ids":["source"],"folder":null}),
        )
        .unwrap();
        hub.place_continuation("source", "second", false, &actor)
            .unwrap();
        assert_eq!(hub.sync_value("folders")["placement"]["second"], "");
        assert!(
            hub.sync_value("mobile-review:second")
                .get("directory")
                .is_none()
        );
    }

    #[test]
    fn legacy_visible_folder_uses_real_actor_and_unplaced_stays_unplaced() {
        let hub = Hub::new();
        for id in ["source", "target", "unplaced", "empty-target"] {
            session(&hub, id, "me");
        }
        let legacy = FolderActor {
            user_id: None,
            sees_all: true,
        };
        hub.sync_apply_as(
            &legacy,
            "folders",
            "legacy-create".into(),
            "create",
            &json!({"id":"legacy", "name":"Old folder"}),
        )
        .unwrap();
        let owner = FolderActor {
            user_id: Some("me".into()),
            sees_all: true,
        };
        hub.sync_apply_as(
            &owner,
            "folders",
            "legacy-place".into(),
            "place",
            &json!({"session_ids":["source"],"folder":"legacy"}),
        )
        .unwrap();
        let restricted = FolderActor {
            user_id: Some("me".into()),
            sees_all: false,
        };
        assert!(hub.continuation_folder("source", &restricted).is_err());
        hub.place_continuation("source", "target", true, &owner)
            .unwrap();
        assert_eq!(hub.sync_value("folders")["placement"]["target"], "legacy");
        assert_eq!(hub.continuation_folder("unplaced", &owner).unwrap(), None);
        hub.place_continuation("unplaced", "empty-target", true, &owner)
            .unwrap();
        assert!(
            hub.sync_value("folders")["placement"]
                .get("empty-target")
                .is_none()
        );
    }
}

#[cfg(test)]
#[path = "session_spawn_tests.rs"]
mod spawn_tests;

/// Fenced two-session pending transfer awaiting atomic SQL commit.
pub struct PendingTransferPlan {
    pub from: String,
    pub to: String,
    pub from_durable_queue: Vec<QueuedMessage>,
    pub from_drafts: Vec<QueuedMessage>,
    pub to_durable_queue: Vec<QueuedMessage>,
    pub to_drafts: Vec<QueuedMessage>,
    mover: crate::prompt_origin::DeliveryOrigin,
    consumed_from_queue: Option<AdmittedQueuedConsume>,
    planned_moved_draft_ids: Vec<String>,
    planned_moved_queue_to_queue_ids: Vec<String>,
    planned_moved_queue_to_drafts_ids: Vec<String>,
    planned_scheduled_ids: Vec<String>,
    pub carried_queue_ids: Vec<String>,
    end_from_explicit: bool,
    guard: PendingTransferGuard,
}

struct PendingTransferGuard {
    hub: Hub,
    from: String,
    to: String,
    released: bool,
}

impl Drop for PendingTransferGuard {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        {
            let mut sessions = self.hub.inner.sessions.lock();
            let mut claims = self.hub.inner.notice_claims.lock();
            for sid in [&self.from, &self.to] {
                if let Some(session) = sessions.get_mut(sid) {
                    session.handoff_fences.transfer_pending = false;
                    self.hub
                        .finish_in_flight_pending_commit(sid, session, &mut claims);
                } else {
                    claims.in_flight_pending_commits.remove(sid);
                }
            }
        }
        self.hub.try_drain(&self.from);
        self.hub.try_drain(&self.to);
    }
}

/// Fenced Cancel Switch + carried pending restoration plan awaiting atomic SQL commit.
pub struct HandoffCancelRestorePlan {
    pub destination: String,
    pub source: String,
    pub taken: QueuedMessage,
    pub expected_dest_queue: Vec<QueuedMessage>,
    pub expected_dest_drafts: Vec<QueuedMessage>,
    pub dest_next_drafts: Vec<QueuedMessage>,
    pub source_durable_next_queue: Vec<QueuedMessage>,
    pub source_next_drafts: Vec<QueuedMessage>,
    mover: crate::prompt_origin::DeliveryOrigin,
    returned_queue_ids: Vec<String>,
    planned_moved_draft_ids: Vec<String>,
    planned_scheduled_ids: Vec<String>,
    guard: HandoffCancelGuard,
}

/// RAII guard fencing prompt dispatch on `session_id` while Cancel Switch
/// commits its single database transaction.
pub struct HandoffCancelGuard {
    hub: Hub,
    session_id: String,
    source_session_id: Option<String>,
    released: bool,
}

impl Drop for HandoffCancelGuard {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        {
            let mut sessions = self.hub.inner.sessions.lock();
            let mut claims = self.hub.inner.notice_claims.lock();
            if let Some(session) = sessions.get_mut(&self.session_id) {
                session.handoff_fences.cancel_pending = false;
                self.hub
                    .finish_in_flight_pending_commit(&self.session_id, session, &mut claims);
            } else {
                claims.in_flight_pending_commits.remove(&self.session_id);
            }
            if let Some(source_id) = &self.source_session_id {
                if let Some(source) = sessions.get_mut(source_id) {
                    source.handoff_fences.transfer_pending = false;
                    self.hub
                        .finish_in_flight_pending_commit(source_id, source, &mut claims);
                } else {
                    claims.in_flight_pending_commits.remove(source_id);
                }
            }
        }
        self.hub.try_drain(&self.session_id);
        if let Some(source_id) = &self.source_session_id {
            self.hub.try_drain(source_id);
        }
    }
}

#[cfg(test)]
mod cancel_restore_tests {
    use super::*;
    use crate::model::SessionOrigin;

    #[test]
    fn restore_continuations_ignores_stale_mark_on_cancelled_destination() {
        let hub = Hub::new();
        hub.create_local_session(
            "src-c".into(),
            "claude-code".into(),
            "/tmp".into(),
            "Source".into(),
            SessionOrigin::Web,
            false,
        );
        hub.create_local_session(
            "dst-c".into(),
            "claude-code".into(),
            "/tmp".into(),
            "Dest".into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_setting(
            format!("{}dst-c", settings_keys::SESSION_CONTINUED_FROM_PREFIX),
            json!("src-c"),
        );
        hub.set_setting(
            crate::session_context::key("dst-c"),
            json!({
                "revision": 2,
                "applied_revision": 2,
                "sources": [],
                "waiting": [],
                "delivery": {
                    "operation": "op-1",
                    "fingerprint": "fp-1",
                    "session_id": "dst-c",
                    "state": "cancelled"
                }
            }),
        );
        hub.restore_continuations();
        assert_eq!(hub.session_info("dst-c").unwrap().meta.continued_from, None);
        assert_eq!(
            hub.setting(&format!(
                "{}dst-c",
                settings_keys::SESSION_CONTINUED_FROM_PREFIX
            )),
            None
        );
    }

    #[test]
    fn restore_continuations_preserves_valid_mark_when_outgoing_handoff_is_cancelled() {
        let hub = Hub::new();
        for (id, title) in [("root-r", "Root"), ("mid-s", "Mid"), ("dst-d", "Dest")] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                title.into(),
                SessionOrigin::Web,
                false,
            );
        }
        // R handed off to S, so S has a valid incoming continued_from = R.
        hub.set_setting(
            format!("{}mid-s", settings_keys::SESSION_CONTINUED_FROM_PREFIX),
            json!("root-r"),
        );
        // Later S handed off to D and the user cancelled that outgoing handoff:
        // S's own context.delivery is cancelled, naming D (not S).
        hub.set_setting(
            crate::session_context::key("mid-s"),
            json!({
                "revision": 3,
                "applied_revision": 3,
                "sources": [],
                "waiting": [],
                "delivery": {
                    "operation": "op-out",
                    "fingerprint": "fp-out",
                    "session_id": "dst-d",
                    "state": "cancelled"
                }
            }),
        );
        hub.restore_continuations();
        assert_eq!(
            hub.session_info("mid-s")
                .unwrap()
                .meta
                .continued_from
                .as_deref(),
            Some("root-r"),
            "cancelling an outgoing handoff must never delete S's valid incoming continuation mark"
        );
        assert_eq!(
            hub.setting(&format!(
                "{}mid-s",
                settings_keys::SESSION_CONTINUED_FROM_PREFIX
            )),
            Some(json!("root-r"))
        );
    }

    #[test]
    fn commit_cancel_handoff_memory_broadcasts_cleared_continued_from() {
        let hub = Hub::new();
        hub.create_local_session(
            "dst-b".into(),
            "claude-code".into(),
            "/tmp".into(),
            "Dest".into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_continued_from("dst-b", Some("src-b".into()));
        hub.submit(
            "dst-b",
            "hello".into(),
            vec![],
            Some("cmid-b".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        let mut rx = hub.subscribe();
        let (_taken, _expected, guard) = hub.begin_cancel_handoff("dst-b", "cmid-b").unwrap();
        hub.commit_cancel_handoff_memory(
            "dst-b",
            "cmid-b",
            crate::session_context::key("dst-b"),
            json!({"revision": 2}),
            guard,
        );
        let mut saw_cleared_meta = false;
        while let Ok(frame) = rx.try_recv() {
            if let super::super::Outbound::SessionUpdated { session } = frame.outbound()
                && session.id == "dst-b"
                && session.continued_from.is_none()
            {
                saw_cleared_meta = true;
            }
        }
        assert!(
            saw_cleared_meta,
            "connected clients must receive a SessionUpdated broadcast with continued_from cleared"
        );
    }

    #[test]
    fn transfer_pending_on_replace_moves_drafts_timers_and_remaining_queue_in_order() {
        let hub = Hub::new();
        let (sched_tx, mut sched_rx) = tokio::sync::mpsc::channel(16);
        hub.set_scheduler_tx(sched_tx);
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
        }
        let caller = crate::prompt_origin::RequestCaller::Person;
        let attachment = vec![json!({"type":"image","mimeType":"image/png","data":"AQID"})];
        // Two drafts on source: one plain with attachment, one scheduled with attachment.
        hub.add_draft(
            "src",
            "plain draft".into(),
            attachment.clone(),
            Some("cmid-d1".into()),
            &caller,
        );
        let fire_at_ms = chrono::Utc::now().timestamp_millis() + 60_000;
        hub.schedule_draft(
            "src",
            None,
            Some("cmid-d2".into()),
            "scheduled draft".into(),
            attachment.clone(),
            fire_at_ms,
            crate::core::Delivery::Back,
            &caller,
        );
        // Drain initial arm command from schedule_draft.
        let _ = sched_rx.try_recv();
        let (_, src_drafts) = hub.queue_and_drafts("src", |_| true).unwrap();
        let plain_draft_id = src_drafts[0].id.clone();
        let sched_draft_id = src_drafts[1].id.clone();
        hub.set_queue_editing("src", Some(plain_draft_id.clone()));
        hub.inner
            .sessions
            .lock()
            .get_mut("src")
            .unwrap()
            .deferred_scheduled_drafts
            .push(sched_draft_id.clone());

        // Three queued messages on source (q1 will be consumed as bootstrap).
        hub.submit(
            "src",
            "first queued".into(),
            attachment.clone(),
            Some("cmid-q1".into()),
            &caller,
        );
        hub.submit(
            "src",
            "second queued".into(),
            attachment.clone(),
            Some("cmid-q2".into()),
            &caller,
        );
        hub.submit(
            "src",
            "third queued".into(),
            vec![],
            Some("cmid-q3".into()),
            &caller,
        );
        let (src_queue, _) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert_eq!(src_queue.len(), 3);
        let q1_id = src_queue[0].id.clone();

        // Destination already has its bootstrap prompt at index 0.
        hub.submit_context(
            "dst",
            "first queued".into(),
            attachment.clone(),
            "context-op1".into(),
            &caller,
        );

        // Drain any earlier wakeup/draft scheduler commands emitted during setup.
        while sched_rx.try_recv().is_ok() {}

        let admitted = AdmittedQueuedConsume {
            id: q1_id.clone(),
            text: "first queued".into(),
            content: attachment.clone(),
        };
        let PendingTransferBegin::Prepared(plan) =
            hub.begin_transfer_pending_on_replace("src", "dst", Some(&admitted), &caller)
        else {
            panic!("expected prepared transfer plan");
        };
        assert_eq!(plan.carried_queue_ids.len(), 2);
        assert!(!hub.commit_transfer_pending_memory(*plan));

        let (src_q_after, src_d_after) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert!(src_q_after.is_empty(), "source queue must be emptied");
        assert!(src_d_after.is_empty(), "source drafts must be emptied");
        {
            let sessions = hub.inner.sessions.lock();
            let src = sessions.get("src").unwrap();
            assert!(src.editing.is_none());
            assert!(src.deferred_scheduled_drafts.is_empty());
        }

        let (dst_q_after, dst_d_after) = hub.queue_and_drafts("dst", |_| true).unwrap();
        let dst_q_texts: Vec<&str> = dst_q_after.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            dst_q_texts,
            vec!["first queued", "second queued", "third queued"],
            "consumed row must not duplicate; remaining queue appends strictly after bootstrap"
        );
        assert_eq!(dst_q_after[1].cmid.as_deref(), Some("cmid-q2"));
        assert_eq!(dst_q_after[1].content, attachment);
        assert_eq!(dst_q_after[2].cmid.as_deref(), Some("cmid-q3"));

        assert_eq!(dst_d_after.len(), 2);
        assert_eq!(dst_d_after[0].id, plain_draft_id);
        assert_eq!(dst_d_after[0].text, "plain draft");
        assert_eq!(dst_d_after[0].content, attachment);
        assert_eq!(
            dst_d_after[0].origin,
            Some(crate::prompt_origin::DeliveryOrigin::Owner)
        );
        assert_eq!(dst_d_after[1].id, sched_draft_id);
        assert_eq!(dst_d_after[1].text, "scheduled draft");
        assert_eq!(dst_d_after[1].content, attachment);
        assert_eq!(
            dst_d_after[1].schedule.as_ref().unwrap().fire_at_ms,
            fire_at_ms
        );

        // Scheduled timer was cancelled on source and armed on destination.
        let mut cmds = Vec::new();
        while let Ok(cmd) = sched_rx.try_recv() {
            cmds.push(cmd);
        }
        assert!(matches!(
            cmds.as_slice(),
            [
                crate::scheduler::ScheduleCmd::CancelDraft { session_id: s1, draft_id: d1 },
                crate::scheduler::ScheduleCmd::ArmDraft { session_id: s2, draft_id: d2, fire_at_ms: f }
            ] if s1 == "src" && d1 == &sched_draft_id && s2 == "dst" && d2 == &sched_draft_id && *f == fire_at_ms
        ));

        // Now verify begin_restore_drafts_on_cancel_replay moves drafts & timers back to src.
        let PendingTransferBegin::Prepared(restore_plan) =
            hub.begin_restore_drafts_on_cancel_replay("dst", "src", &caller)
        else {
            panic!("expected prepared restore plan");
        };
        hub.commit_transfer_pending_memory(*restore_plan);
        let (_, dst_d_restored) = hub.queue_and_drafts("dst", |_| true).unwrap();
        let (_, src_d_restored) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert!(dst_d_restored.is_empty());
        assert_eq!(src_d_restored.len(), 2);
        assert_eq!(src_d_restored[0].text, "plain draft");
        assert_eq!(src_d_restored[1].text, "scheduled draft");
        let mut restore_cmds = Vec::new();
        while let Ok(cmd) = sched_rx.try_recv() {
            restore_cmds.push(cmd);
        }
        assert!(matches!(
            restore_cmds.as_slice(),
            [
                crate::scheduler::ScheduleCmd::CancelDraft { session_id: s1, draft_id: d1 },
                crate::scheduler::ScheduleCmd::ArmDraft { session_id: s2, draft_id: d2, fire_at_ms: f }
            ] if s1 == "dst" && d1 == &sched_draft_id && s2 == "src" && d2 == &sched_draft_id && *f == fire_at_ms
        ));
    }

    #[test]
    fn replace_keeps_runtime_notices_and_withdrawing_rows_and_parks_paused_queue_as_drafts() {
        let hub = Hub::new();
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
        }
        let caller = crate::prompt_origin::RequestCaller::Person;
        hub.set_paused("src", true);
        hub.submit(
            "src",
            "held prompt 1".into(),
            vec![],
            Some("cmid-u1".into()),
            &caller,
        );
        hub.submit(
            "src",
            "withdrawing prompt".into(),
            vec![],
            Some("cmid-w".into()),
            &caller,
        );
        hub.submit(
            "src",
            "held prompt 2".into(),
            vec![],
            Some("cmid-u2".into()),
            &caller,
        );
        // Inject a runtime ledger completion notice into src.queue directly.
        let withdrawing_id;
        {
            let mut sessions = hub.inner.sessions.lock();
            let src = sessions.get_mut("src").unwrap();
            withdrawing_id = src.queue[1].id.clone();
            src.queue.push(QueuedMessage {
                id: "q-notice".into(),
                text: "[Matrix] subagent finished".into(),
                content: vec![],
                cmid: Some(format!(
                    "{}sub-1",
                    crate::agent_model::SUBAGENT_NOTICE_PREFIX
                )),
                schedule: None,
                origin: None,
                initiator: None,
                explicit: None,
            });
        }
        hub.inner
            .notice_claims
            .lock()
            .withdrawing_row_ids
            .insert(("src".into(), withdrawing_id.clone()));

        // Runtime ledger notice and withdrawing row must not be exposed by queued_message.
        assert!(hub.queued_message("src", "q-notice").is_none());
        assert!(hub.queued_message("src", &withdrawing_id).is_none());
        assert!(hub.has_runtime_ledger_notice_queued("src"));

        hub.submit_context(
            "dst",
            "bootstrap".into(),
            vec![],
            "context-op".into(),
            &caller,
        );
        let PendingTransferBegin::Prepared(plan) =
            hub.begin_transfer_pending_on_replace("src", "dst", None, &caller)
        else {
            panic!("expected prepared transfer plan");
        };
        assert!(
            plan.carried_queue_ids.is_empty(),
            "paused source rows must land in destination drafts, not destination queue"
        );
        hub.commit_transfer_pending_memory(*plan);

        let (src_q, _) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert_eq!(
            src_q.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec![withdrawing_id.as_str(), "q-notice"]
        );
        let (dst_q, dst_d) = hub.queue_and_drafts("dst", |_| true).unwrap();
        assert_eq!(
            dst_q.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            vec!["bootstrap"]
        );
        assert_eq!(
            dst_d.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            vec!["held prompt 1", "held prompt 2"]
        );
        assert!(!hub.session_info("dst").unwrap().meta.paused);
    }

    #[test]
    fn replace_preserves_concurrent_edit_to_consume_queued_id_as_destination_draft() {
        let hub = Hub::new();
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
        }
        let caller = crate::prompt_origin::RequestCaller::Person;
        hub.submit(
            "src",
            "original text".into(),
            vec![],
            Some("cmid-edit".into()),
            &caller,
        );
        let q1_id = hub.queue_and_drafts("src", |_| true).unwrap().0[0]
            .id
            .clone();
        let admitted = AdmittedQueuedConsume {
            id: q1_id.clone(),
            text: "original text".into(),
            content: vec![],
        };
        // User edits q1 concurrently while Replace prepares.
        hub.edit_queued("src", &q1_id, "edited during prep".into(), vec![], &caller);
        hub.submit_context(
            "dst",
            "original text".into(),
            vec![],
            "context-op".into(),
            &caller,
        );
        let PendingTransferBegin::Prepared(plan) =
            hub.begin_transfer_pending_on_replace("src", "dst", Some(&admitted), &caller)
        else {
            panic!("expected prepared transfer plan");
        };
        hub.commit_transfer_pending_memory(*plan);

        let (src_q, _) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert!(src_q.is_empty());
        let (dst_q, dst_d) = hub.queue_and_drafts("dst", |_| true).unwrap();
        assert_eq!(dst_q.len(), 1);
        assert_eq!(dst_q[0].text, "original text");
        assert_eq!(dst_d.len(), 1);
        assert_eq!(dst_d[0].text, "edited during prep");
    }

    #[test]
    fn cancel_handoff_with_restore_returns_carried_queue_and_drafts_even_when_dest_trashed() {
        let hub = Hub::new();
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
        }
        let caller = crate::prompt_origin::RequestCaller::Person;
        hub.set_continued_from("dst", Some("src".into()));
        hub.add_draft(
            "dst",
            "carried draft".into(),
            vec![],
            Some("d1".into()),
            &caller,
        );
        hub.submit_context(
            "dst",
            "bootstrap".into(),
            vec![],
            "context-op".into(),
            &caller,
        );
        hub.submit(
            "dst",
            "carried q2".into(),
            vec![],
            Some("q2".into()),
            &caller,
        );
        hub.submit(
            "dst",
            "carried q3".into(),
            vec![],
            Some("q3".into()),
            &caller,
        );
        let (dst_q, _) = hub.queue_and_drafts("dst", |_| true).unwrap();
        let carried_ids = vec![dst_q[1].id.clone(), dst_q[2].id.clone()];

        assert!(hub.handoff_queue_cancellable("dst", "context-op", &carried_ids));
        // Adding an uncarried prompt blocks cancel.
        hub.submit(
            "dst",
            "new user msg".into(),
            vec![],
            Some("q4".into()),
            &caller,
        );
        assert!(!hub.handoff_queue_cancellable("dst", "context-op", &carried_ids));
        let q4_id = hub.queue_and_drafts("dst", |_| true).unwrap().0[3]
            .id
            .clone();
        assert!(hub.remove_queued("dst", &q4_id));

        // Mark dst as already in Trash — cancel restore MUST still succeed!
        hub.inner
            .sessions
            .lock()
            .get_mut("dst")
            .unwrap()
            .meta
            .trashed_at_ms = Some(12345);
        let CancelHandoffBegin::Prepared(plan) = hub.begin_cancel_handoff_with_restore(
            "dst",
            "src",
            "context-op",
            &carried_ids,
            &caller,
        ) else {
            panic!("expected prepared cancel plan on trashed destination with carried queue");
        };
        assert_eq!(plan.taken.text, "bootstrap");
        hub.commit_cancel_handoff_memory_with_restore(
            *plan,
            crate::session_context::key("dst"),
            json!({"revision": 2}),
        );

        let (dst_q_after, dst_d_after) = hub.queue_and_drafts("dst", |_| true).unwrap();
        assert!(dst_q_after.is_empty());
        assert!(dst_d_after.is_empty());
        let (src_q_after, src_d_after) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert_eq!(
            src_q_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["carried q2", "carried q3"]
        );
        assert_eq!(
            src_d_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["carried draft"]
        );
    }

    #[test]
    fn begin_context_edit_allows_staging_next_agent_with_queued_messages() {
        let hub = Hub::new();
        hub.create_local_session(
            "queued-src".into(),
            "claude-code".into(),
            "/tmp".into(),
            "Queued".into(),
            SessionOrigin::Web,
            false,
        );
        hub.submit(
            "queued-src",
            "waiting".into(),
            vec![],
            Some("cmid-1".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(hub.session_info("queued-src").unwrap().queue_count, 1);
        let guard = hub.begin_context_edit("queued-src", false);
        assert!(
            guard.is_ok(),
            "staging next_agent must succeed even when queue is non-empty"
        );
    }

    #[test]
    fn replace_transfer_fences_dispatch_and_applies_live_delta_on_commit() {
        let (store_tx, mut store_rx) = crate::core::StoreSink::channel(
            64,
            std::sync::Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub = Hub::with_store(Some(store_tx));
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
            hub.set_status(id, crate::agent_model::Status::Running, None);
        }
        let caller = crate::prompt_origin::RequestCaller::Person;
        hub.submit(
            "src",
            "q-consume".into(),
            vec![],
            Some("c-1".into()),
            &caller,
        );
        hub.submit("src", "q-carry".into(), vec![], Some("c-2".into()), &caller);
        hub.add_draft("src", "d-edit".into(), vec![], Some("d-1".into()), &caller);
        let (src_q, src_d) = hub.queue_and_drafts("src", |_| true).unwrap();
        let consume_id = src_q[0].id.clone();
        let carry_id = src_q[1].id.clone();
        let draft_id = src_d[0].id.clone();
        hub.submit_context("dst", "bootstrap".into(), vec![], "ctx-op".into(), &caller);
        while store_rx.try_recv().is_ok() {}

        let admitted = AdmittedQueuedConsume {
            id: consume_id.clone(),
            text: "q-consume".into(),
            content: vec![],
        };
        let PendingTransferBegin::Prepared(plan) =
            hub.begin_transfer_pending_on_replace("src", "dst", Some(&admitted), &caller)
        else {
            panic!("expected prepared plan");
        };

        // 1) Destination dispatch is fenced while transfer is in flight!
        assert_eq!(
            hub.drain_decision_for("dst", true, true),
            Some(crate::matrix_session_rules::queue::Decision::NotReady),
            "transfer_pending must block destination dispatch while SQL awaits"
        );
        // Contended concurrent begin returns Contended (not NoChanges/Ineligible).
        assert!(matches!(
            hub.begin_transfer_pending_on_replace("src", "dst", None, &caller),
            PendingTransferBegin::Contended
        ));

        // 2) Simulate concurrent mutations during the SQL await window:
        //    - Requeue / new prompt on destination
        //    - New prompt & new draft on source
        //    - Edit to a moved draft on source
        //    - Edit to consume_queued_id on source (must become draft on dst!)
        //    - Edit to carried queue row on source
        hub.submit(
            "dst",
            "requeued-or-new".into(),
            vec![],
            Some("dst-new".into()),
            &caller,
        );
        hub.add_draft(
            "dst",
            "dst-concurrent-draft".into(),
            vec![],
            Some("dd-new".into()),
            &caller,
        );
        hub.submit(
            "src",
            "src-concurrent-q".into(),
            vec![],
            Some("src-new".into()),
            &caller,
        );
        hub.add_draft(
            "src",
            "src-concurrent-d".into(),
            vec![],
            Some("sd-new".into()),
            &caller,
        );
        assert!(hub.edit_draft("src", &draft_id, "d-edited-mid-sql".into(), vec![], &caller));
        assert!(hub.edit_queued(
            "src",
            &consume_id,
            "consume-edited-mid-sql".into(),
            vec![],
            &caller
        ));
        assert!(hub.edit_queued(
            "src",
            &carry_id,
            "q-carry-edited-mid-sql".into(),
            vec![],
            &caller
        ));

        // No store writes leaked while in_flight_pending_commits held both sessions.
        let mut mid_writes = Vec::new();
        while let Ok(w) = store_rx.try_recv() {
            if matches!(w, crate::core::StoreWrite::UpdatePending { .. }) {
                mid_writes.push(w);
            }
        }
        assert!(mid_writes.is_empty());

        let needs_flush = hub.commit_transfer_pending_memory(*plan);
        assert!(
            needs_flush,
            "live divergence must trigger write-behind merge flush"
        );

        // Destination preserved bootstrap + concurrent submit + carried edited row (not overwritten!).
        let (dst_q_after, dst_d_after) = hub.queue_and_drafts("dst", |_| true).unwrap();
        assert_eq!(
            dst_q_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["bootstrap", "requeued-or-new", "q-carry-edited-mid-sql"]
        );
        assert_eq!(
            dst_d_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec![
                "dst-concurrent-draft",
                "d-edited-mid-sql",
                "consume-edited-mid-sql"
            ]
        );
        // Source kept brand-new concurrent prompt & draft (not overwritten!).
        let (src_q_after, src_d_after) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert_eq!(
            src_q_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["src-concurrent-q"]
        );
        assert_eq!(
            src_d_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["src-concurrent-d"]
        );

        // Both sessions enqueued merged StoreWrite::UpdatePending so DB and memory converge.
        let mut flushed_sessions = Vec::new();
        while let Ok(w) = store_rx.try_recv() {
            if let crate::core::StoreWrite::UpdatePending {
                session_id,
                queue,
                drafts,
                ..
            } = w
            {
                if session_id == "dst" {
                    assert_eq!(queue.len(), 3);
                    assert_eq!(drafts.len(), 3);
                } else if session_id == "src" {
                    assert_eq!(queue.len(), 1);
                    assert_eq!(drafts.len(), 1);
                }
                flushed_sessions.push(session_id);
            }
        }
        assert!(flushed_sessions.contains(&"src".to_owned()));
        assert!(flushed_sessions.contains(&"dst".to_owned()));
    }

    #[test]
    fn replace_transfer_does_not_reinsert_prompt_drained_during_sql_await() {
        let (store_tx, mut store_rx) = crate::core::StoreSink::channel(
            64,
            std::sync::Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub = Hub::with_store(Some(store_tx));
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
        }
        let caller = crate::prompt_origin::RequestCaller::Person;
        hub.submit(
            "src",
            "followup".into(),
            vec![],
            Some("f-1".into()),
            &caller,
        );
        hub.submit_context("dst", "bootstrap".into(), vec![], "ctx-op".into(), &caller);
        while store_rx.try_recv().is_ok() {}

        let PendingTransferBegin::Prepared(plan) =
            hub.begin_transfer_pending_on_replace("src", "dst", None, &caller)
        else {
            panic!("expected prepared plan");
        };
        // Simulate bootstrap leaving dst.queue during the SQL await window
        // (e.g. a hypothetical drain/removal) — commit MUST NOT put it back!
        {
            let mut sessions = hub.inner.sessions.lock();
            sessions.get_mut("dst").unwrap().queue.remove(0);
        }
        let needs_flush = hub.commit_transfer_pending_memory(*plan);
        assert!(needs_flush);
        let (dst_q_after, _) = hub.queue_and_drafts("dst", |_| true).unwrap();
        assert_eq!(
            dst_q_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["followup"],
            "drained bootstrap prompt must never be re-inserted by commit"
        );
    }

    #[test]
    fn cancel_handoff_commit_preserves_concurrent_submits_and_edits_during_sql_await() {
        let (store_tx, mut store_rx) = crate::core::StoreSink::channel(
            64,
            std::sync::Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub = Hub::with_store(Some(store_tx));
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
        }
        let caller = crate::prompt_origin::RequestCaller::Person;
        hub.set_continued_from("dst", Some("src".into()));
        hub.add_draft(
            "dst",
            "dst-draft".into(),
            vec![],
            Some("dd-1".into()),
            &caller,
        );
        hub.submit_context("dst", "bootstrap".into(), vec![], "ctx-op".into(), &caller);
        hub.submit(
            "dst",
            "carried-q".into(),
            vec![],
            Some("cq-1".into()),
            &caller,
        );
        let (dst_q, dst_d) = hub.queue_and_drafts("dst", |_| true).unwrap();
        let carried_ids = vec![dst_q[1].id.clone()];
        let dst_draft_id = dst_d[0].id.clone();
        while store_rx.try_recv().is_ok() {}

        let CancelHandoffBegin::Prepared(plan) =
            hub.begin_cancel_handoff_with_restore("dst", "src", "ctx-op", &carried_ids, &caller)
        else {
            panic!("expected prepared cancel plan");
        };
        // Contention during Cancel Switch returns Contended.
        assert!(matches!(
            hub.begin_cancel_handoff_with_restore("dst", "src", "ctx-op", &carried_ids, &caller),
            CancelHandoffBegin::Contended
        ));
        assert!(matches!(
            hub.begin_restore_drafts_on_cancel_replay("dst", "src", &caller),
            PendingTransferBegin::Contended
        ));

        // Simulate concurrent mutations during Cancel SQL await:
        // - Brand-new prompt & draft added on dst
        // - Concurrent edit to dst-draft
        // - Brand-new prompt & draft added on src
        hub.submit(
            "dst",
            "new-dst-prompt".into(),
            vec![],
            Some("nd-1".into()),
            &caller,
        );
        hub.add_draft(
            "dst",
            "new-dst-draft".into(),
            vec![],
            Some("ndd-1".into()),
            &caller,
        );
        assert!(hub.edit_draft(
            "dst",
            &dst_draft_id,
            "dst-draft-edited".into(),
            vec![],
            &caller
        ));
        hub.submit(
            "src",
            "new-src-prompt".into(),
            vec![],
            Some("ns-1".into()),
            &caller,
        );
        hub.add_draft(
            "src",
            "new-src-draft".into(),
            vec![],
            Some("nsd-1".into()),
            &caller,
        );

        let needs_flush = hub.commit_cancel_handoff_memory_with_restore(
            *plan,
            crate::session_context::key("dst"),
            json!({"revision": 2}),
        );
        assert!(needs_flush);

        let (dst_q_after, dst_d_after) = hub.queue_and_drafts("dst", |_| true).unwrap();
        assert_eq!(
            dst_q_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["new-dst-prompt"],
            "cancel commit must not wipe concurrent submits on dst"
        );
        assert_eq!(
            dst_d_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["new-dst-draft"]
        );
        let (src_q_after, src_d_after) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert_eq!(
            src_q_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["new-src-prompt", "carried-q"]
        );
        assert_eq!(
            src_d_after
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            vec!["new-src-draft", "dst-draft-edited"]
        );
    }

    #[test]
    fn copy_drafts_for_fork_is_idempotent_strips_schedules_and_skips_recovery_and_queue() {
        let hub = Hub::new();
        let caller = crate::prompt_origin::RequestCaller::Person;
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "codex".into(),
                "/worktree".into(),
                "perf optimized".into(),
                crate::core::SessionOrigin::Web,
                false,
            );
        }
        hub.add_draft("src", "draft-a".into(), vec![], Some("da".into()), &caller);
        hub.schedule_draft(
            "src",
            None,
            Some("ds".into()),
            "scheduled-draft".into(),
            vec![],
            chrono::Utc::now().timestamp_millis() + 60_000,
            crate::core::Delivery::Back,
            &caller,
        );
        hub.add_draft(
            "src",
            "recovery-note".into(),
            vec![],
            Some("recovery-op-1".into()),
            &caller,
        );
        hub.submit(
            "src",
            "live-queued".into(),
            vec![],
            Some("lq-1".into()),
            &caller,
        );

        let first = hub.copy_drafts_for_fork("src", "dst", &caller);
        assert_eq!(first, Ok(2));
        let second = hub.copy_drafts_for_fork("src", "dst", &caller);
        assert_eq!(second, Ok(0), "retry must not duplicate copied drafts");

        let (src_q, src_d) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert_eq!(src_q.len(), 1);
        assert_eq!(
            src_d.len(),
            3,
            "source drafts must remain untouched on fork"
        );

        let (dst_q, dst_d) = hub.queue_and_drafts("dst", |_| true).unwrap();
        assert!(
            dst_q.is_empty(),
            "live queue must not auto-dispatch on fork"
        );
        assert_eq!(
            dst_d.iter().map(|d| d.text.as_str()).collect::<Vec<_>>(),
            vec!["draft-a", "scheduled-draft"]
        );
        assert!(
            dst_d.iter().all(|d| d.schedule.is_none()),
            "scheduled draft timers must be stripped on fork"
        );
    }

    #[test]
    fn place_fork_dedups_fork_suffix_and_inherits_review_comparison_and_bindings() {
        let hub = Hub::new();
        let actor = FolderActor {
            user_id: None,
            sees_all: true,
        };
        for (id, title) in [("src", "perf optimized (fork)"), ("dst", "New")] {
            hub.create_local_session(
                id.into(),
                "codex".into(),
                "/worktree".into(),
                title.into(),
                crate::core::SessionOrigin::Web,
                false,
            );
        }
        hub.sync_apply(
            "mobile-review:src",
            "r1".into(),
            "setDirectory",
            &json!({"directory": "session::src"}),
        )
        .unwrap();
        hub.sync_apply(
            "mobile-review:src",
            "r2".into(),
            "setComparison",
            &json!({"comparison": ""}),
        )
        .unwrap();
        hub.sync_apply(
            "mobile-review:src",
            "r3".into(),
            "bind",
            &json!({"context": "workspace::hawk::matrix"}),
        )
        .unwrap();
        hub.sync_apply(
            "mobile-review:src",
            "r4".into(),
            "bind",
            &json!({"context": "session::src"}),
        )
        .unwrap();

        hub.place_fork("src", "dst", &actor).unwrap();
        let dst = hub.session_info("dst").unwrap().meta;
        assert_eq!(dst.title, "perf optimized (fork)");
        let review = hub.sync_value("mobile-review:dst");
        assert_eq!(review["directory"], json!("session::dst"));
        assert_eq!(review["comparison"], json!(""));
        assert_eq!(
            review["bindings"],
            json!(["workspace::hawk::matrix", "session::dst"])
        );
    }
}
