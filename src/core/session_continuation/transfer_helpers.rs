//! Pure planning, live-delta extraction, and fence state helpers for
//! cross-session Replace transfer and Cancel Switch restoration.
use super::{HandoffCancelRestorePlan, PendingTransferPlan};
use crate::core::Hub;
use crate::core::{QueuedMessage, Session, hub_managed_calls::NoticeClaims};
use crate::prompt_origin::DeliveryOrigin;
use std::collections::HashMap;

pub(super) const DRAFTS_NOT_READ: &str =
    "The drafts of this session cannot be read now; retry shortly";
pub(super) const MOVED_COPY: &str =
    "Another part of Matrix keeps the messages of the copy now, so it gets no drafts";

/// Per-session dispatch fences for Cancel Switch and cross-session pending transfer.
#[derive(Default)]
pub(in crate::core) struct HandoffFences {
    pub(in crate::core) cancel_pending: bool,
    pub(in crate::core) transfer_pending: bool,
    /// The live session that took over this one's work, re-derived with the
    /// sidebar parents. Automatic turns wait for the settlement to move them
    /// there instead of waking the replaced agent.
    pub(in crate::core) superseded_by: Option<String>,
    /// The completion notice that would have started the worker during a Clear,
    /// a move or a fork. It asks once more when that ends. Not stored: after a
    /// restart the notice reconciliation wakes the session.
    pub(in crate::core) waiting_wake: Option<String>,
}

impl HandoffFences {
    pub(in crate::core) fn blocks_dispatch(&self) -> bool {
        self.cancel_pending || self.transfer_pending
    }

    /// Whether a queue head is a completion notice that belongs to the
    /// session that took over.
    pub(in crate::core) fn holds_notice(&self, cmid: Option<&str>) -> bool {
        self.superseded_by.is_some()
            && cmid.is_some_and(crate::agent_model::is_runtime_ledger_notice_cmid)
    }
}

/// Outcome of previewing and fencing a cross-session pending transfer.
pub enum PendingTransferBegin {
    Prepared(Box<PendingTransferPlan>),
    NoChanges,
    Contended,
    Ineligible,
}

/// Outcome of previewing and fencing Cancel Switch with carried pending restore.
pub enum CancelHandoffBegin {
    Prepared(Box<HandoffCancelRestorePlan>),
    Contended,
    Refused,
}

/// Snapshot of a queued row admitted as the Replace bootstrap prompt.
#[derive(Debug, Clone)]
pub struct AdmittedQueuedConsume {
    pub id: String,
    pub text: String,
    pub content: Vec<serde_json::Value>,
}

impl Hub {
    /// Whether the Hub cannot move queue and drafts between these two. An actor
    /// keeps those of its session, and the Hub's rows of it stay empty.
    pub(super) fn pending_never_moves(&self, from: &str, to: &str) -> bool {
        let of_an_actor = |session: &str| self.is_actor_session(session);
        from == to || self.is_managed_child(to) || of_an_actor(from) || of_an_actor(to)
    }
}

pub(super) fn sessions_accept_pending_transfer(
    sessions: &HashMap<String, Session>,
    from: &str,
    to: &str,
    allow_trashed_from: bool,
) -> bool {
    let (Some(src), Some(dst)) = (sessions.get(from), sessions.get(to)) else {
        return false;
    };
    !src.meta.closing
        && !dst.meta.closing
        && (allow_trashed_from || (!src.trash_pending && src.meta.trashed_at_ms.is_none()))
        && !dst.trash_pending
        && dst.meta.trashed_at_ms.is_none()
}

pub(in crate::core) fn draft_is_reserved(
    s: &Session,
    claims: &NoticeClaims,
    session_id: &str,
    draft_id: &str,
) -> bool {
    s.activating_recovery_drafts.contains(draft_id)
        || s.steer_reservations.values().any(|r| r.row_id == draft_id)
        || claims
            .withdrawing_row_ids
            .contains(&(session_id.to_owned(), draft_id.to_owned()))
}

pub(super) fn queue_row_is_non_movable(
    s: &Session,
    claims: &NoticeClaims,
    session_id: &str,
    row: &QueuedMessage,
) -> bool {
    s.steer_reservations.values().any(|r| r.row_id == row.id)
        || claims
            .withdrawing_row_ids
            .contains(&(session_id.to_owned(), row.id.clone()))
        || row.cmid.as_deref().is_some_and(|cmid| {
            s.in_flight_dispatch_cmids.contains(cmid)
                || crate::agent_model::is_runtime_ledger_notice_cmid(cmid)
                || claims
                    .withdrawing
                    .contains(&(session_id.to_owned(), cmid.to_owned()))
        })
}

/// A trusted completion notice still waiting for its recipient's turn.
pub(super) fn is_undelivered_notice(
    s: &Session,
    claims: &NoticeClaims,
    session_id: &str,
    row: &QueuedMessage,
    cmid: &str,
) -> bool {
    crate::agent_model::is_runtime_ledger_notice_cmid(cmid)
        // Only the Controller's own rows: a caller may have typed the prefix.
        && !matches!(
            row.origin,
            None | Some(
                DeliveryOrigin::Owner | DeliveryOrigin::Automation | DeliveryOrigin::Peer { .. }
            )
        )
        && !s.in_flight_dispatch_cmids.contains(cmid)
        && !s.steer_reservations.values().any(|r| r.row_id == row.id)
        && !claims
            .withdrawing_row_ids
            .contains(&(session_id.to_owned(), row.id.clone()))
        && !claims
            .withdrawing
            .contains(&(session_id.to_owned(), cmid.to_owned()))
}

pub(super) fn waits_as_notice(
    s: &Session,
    claims: &NoticeClaims,
    session_id: &str,
    row: &QueuedMessage,
) -> bool {
    row.cmid
        .as_deref()
        .is_some_and(|cmid| is_undelivered_notice(s, claims, session_id, row, cmid))
}

pub(super) fn has_row_or_cmid(list: &[QueuedMessage], candidate: &QueuedMessage) -> bool {
    list.iter().any(|existing| {
        existing.id == candidate.id || (candidate.cmid.is_some() && existing.cmid == candidate.cmid)
    })
}

pub(super) fn append_dedup(target: &mut Vec<QueuedMessage>, incoming: &mut Vec<QueuedMessage>) {
    for row in incoming.drain(..) {
        if !has_row_or_cmid(target, &row) {
            target.push(row);
        }
    }
}

pub(in crate::core) fn prepare_moved_draft(
    mut draft: QueuedMessage,
    mover: &DeliveryOrigin,
) -> QueuedMessage {
    if !mover.is_owner() {
        if draft.origin.as_ref() != Some(mover) {
            draft.cmid = None;
        }
        draft.origin = Some(mover.clone());
    }
    draft.initiator = None;
    draft.explicit = None;
    draft
}

#[allow(clippy::type_complexity)]
pub(super) fn plan_movable_drafts(
    src: &Session,
    claims: &NoticeClaims,
    source_id: &str,
    mover: &DeliveryOrigin,
) -> (
    Vec<QueuedMessage>,
    Vec<QueuedMessage>,
    Vec<(String, i64)>,
    Vec<String>,
) {
    let mut kept = Vec::with_capacity(src.drafts.len());
    let mut moved = Vec::new();
    let mut scheduled = Vec::new();
    let mut moved_ids = Vec::new();
    for draft in &src.drafts {
        if draft_is_reserved(src, claims, source_id, &draft.id) {
            kept.push(draft.clone());
            continue;
        }
        moved_ids.push(draft.id.clone());
        let prepared = prepare_moved_draft(draft.clone(), mover);
        if let Some(sc) = &prepared.schedule {
            scheduled.push((prepared.id.clone(), sc.fire_at_ms));
        }
        moved.push(prepared);
    }
    (kept, moved, scheduled, moved_ids)
}

#[allow(clippy::type_complexity)]
pub(super) fn plan_movable_queue(
    src: &Session,
    claims: &NoticeClaims,
    source_id: &str,
    consume: Option<&AdmittedQueuedConsume>,
    mover: &DeliveryOrigin,
) -> (
    Vec<QueuedMessage>,
    Option<AdmittedQueuedConsume>,
    Vec<QueuedMessage>,
    Vec<QueuedMessage>,
) {
    let mut kept = Vec::with_capacity(src.queue.len());
    let mut to_queue = Vec::new();
    let mut to_drafts = Vec::new();
    let mut consumed = None;
    for row in &src.queue {
        if queue_row_is_non_movable(src, claims, source_id, row) {
            kept.push(row.clone());
            continue;
        }
        if let Some(admitted) = consume
            && admitted.id == row.id
        {
            if row.text == admitted.text && row.content == admitted.content {
                consumed = Some(admitted.clone());
            } else {
                // Edited concurrently during Replace preparation: preserve the
                // edited row as a draft on the destination instead of discarding.
                let mut edited = prepare_moved_draft(row.clone(), mover);
                edited.schedule = None;
                to_drafts.push(edited);
            }
            continue;
        }
        if src.meta.paused {
            // Pause is never copied: park held user queued prompts in the
            // destination's drafts so they do not auto-dispatch behind bootstrap.
            let mut parked = prepare_moved_draft(row.clone(), mover);
            parked.schedule = None;
            to_drafts.push(parked);
        } else {
            let mut carried = row.clone();
            carried.explicit = None;
            to_queue.push(carried);
        }
    }
    (kept, consumed, to_queue, to_drafts)
}

pub(super) fn take_live_drafts_by_ids(
    from: &mut Session,
    claims: &NoticeClaims,
    from_id: &str,
    ids: &[String],
    mover: &DeliveryOrigin,
) -> (Vec<QueuedMessage>, Vec<(String, i64)>, Vec<String>) {
    let mut moved = Vec::new();
    let mut armed = Vec::new();
    let mut cancelled_timers = Vec::new();
    for id in ids {
        if draft_is_reserved(from, claims, from_id, id) {
            continue;
        }
        let Some(pos) = from.drafts.iter().position(|d| &d.id == id) else {
            continue;
        };
        let live = from.drafts.remove(pos);
        from.deferred_scheduled_drafts.retain(|d| d != id);
        if from.editing.as_deref() == Some(id.as_str()) {
            from.editing = None;
            from.editing_token = None;
        }
        let had_schedule = live.schedule.is_some();
        let prepared = prepare_moved_draft(live, mover);
        if let Some(sc) = &prepared.schedule {
            armed.push((prepared.id.clone(), sc.fire_at_ms));
        }
        if had_schedule {
            cancelled_timers.push(prepared.id.clone());
        }
        moved.push(prepared);
    }
    (moved, armed, cancelled_timers)
}

pub(super) fn take_live_queue_by_ids(
    from: &mut Session,
    claims: &NoticeClaims,
    from_id: &str,
    ids: &[String],
) -> Vec<QueuedMessage> {
    let mut moved = Vec::new();
    for id in ids {
        let Some(pos) = from.queue.iter().position(|r| &r.id == id) else {
            continue;
        };
        if queue_row_is_non_movable(from, claims, from_id, &from.queue[pos]) {
            continue;
        }
        let mut live = from.queue.remove(pos);
        if from.editing.as_deref() == Some(id.as_str()) {
            from.editing = None;
            from.editing_token = None;
        }
        live.explicit = None;
        moved.push(live);
    }
    moved
}

fn pending_lists_equal(a: &[QueuedMessage], b: &[QueuedMessage]) -> bool {
    a.len() == b.len() && serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

/// Copies of `drafts`, none of which anything else decides about now.
pub fn plan_fork_draft_copies(
    drafts: Vec<QueuedMessage>,
    source_id: &str,
    mover: &DeliveryOrigin,
    mut mint_id: impl FnMut() -> String,
) -> Vec<QueuedMessage> {
    drafts
        .into_iter()
        .filter(|draft| {
            !draft.id.starts_with("recovery-")
                && !draft
                    .cmid
                    .as_deref()
                    .is_some_and(|cid| cid.starts_with("recovery-"))
        })
        .map(|draft| {
            let orig_id = draft.id.clone();
            let mut copied = prepare_moved_draft(draft, mover);
            copied.id = mint_id();
            copied.schedule = None;
            copied.cmid = Some(format!("fork-draft:{source_id}:{orig_id}"));
            copied
        })
        .collect()
}

pub(super) fn mark_dirty_if_diverged(
    claims: &mut NoticeClaims,
    session_id: &str,
    live_durable_q: &[QueuedMessage],
    sql_durable_q: &[QueuedMessage],
    live_drafts: &[QueuedMessage],
    sql_drafts: &[QueuedMessage],
) -> bool {
    let diverged = !pending_lists_equal(live_durable_q, sql_durable_q)
        || !pending_lists_equal(live_drafts, sql_drafts);
    let mut needs_flush = diverged;
    if let Some(deferred) = claims.in_flight_pending_commits.get_mut(session_id) {
        if diverged {
            deferred.dirty = true;
        }
        needs_flush = deferred.dirty
            || !deferred.settled_notices.is_empty()
            || !deferred.released_claims.is_empty()
            || !deferred.retired_dispatches.is_empty();
    }
    needs_flush
}
