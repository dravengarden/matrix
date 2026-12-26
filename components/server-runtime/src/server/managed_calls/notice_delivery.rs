//! Durable completion-notification lifecycle for opted-in Managed Calls
//! (Phase 2A of wait-cache observability).
//!
//! Coordinates dispatch fencing, startup reconciliation across Controller
//! restarts and native session rollover, and late Machine reconnect wakeups.
//! Live transcript event projection commits atomically inside the store's
//! `upsert_event_batch_with_anchors` transaction.

use super::super::AppState;
use crate::agent_model::{CALL_NOTICE_PREFIX, NoticeKind, Status, is_runtime_ledger_notice_cmid};
use crate::core::{Hub, WorkOwner};
use crate::store::{
    CallNoticeDelivery, DispatchClaim, LegacyAdoptionOutcome, NoticeDeliveryState, Store,
};

mod decision;
mod handoff;
pub(in crate::server::managed_calls) mod missing_results;
mod moved;
mod s3;
mod unanswered;
pub use handoff::{HandedOff, handed_off_notice, settle_handed_off_notice};
pub(in crate::server) use unanswered::settle_unanswered_notice;
pub(in crate::server::managed_calls) use unanswered::watch_unanswered;
#[cfg(test)]
mod moved_tests;
#[cfg(test)]
mod recovery_tests;
#[cfg(test)]
mod tests;

/// Complete a call of `parent`, and send it the notice.
#[cfg(test)]
pub(in crate::server) async fn complete_and_notify(
    hub: &Hub,
    store: &Store,
    parent: &str,
    call_id: &str,
) {
    let done = tests::admit_and_complete_call(store, parent, call_id, now_ms()).await;
    super::runner::outcome::notify_parent_in(hub, Some(store), &done).await;
}
#[cfg(test)]
mod unreadable_tests;

const RECOVERY_PAGE_SIZE: i64 = 200;
pub(in crate::server) const MAX_CONFLICT_RETRIES: usize = 3;
const IRRECOVERABLE_SWEEPS: usize = 6;
const IRRECOVERABLE_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Durable identity of one claimed `call-notice:` dispatch attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeDispatchToken {
    pub stamp: i64,
    pub command_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchGate {
    /// Proceed to hand the prompt to the worker, carrying the stamped claim
    /// token + command ID (when tracked in `managed_call_notices`) so
    /// non-delivery paths authenticate and release only this exact claim.
    Proceed(Option<NoticeDispatchToken>),
    /// Notice was already dispatched, accepted, consumed, or marked unknown.
    DropDuplicate,
    /// Durable state could not be updated; requeue without dropping.
    Requeue(String),
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn new_dispatch_command_id() -> String {
    format!("call-notice-cmd-{}", uuid::Uuid::new_v4())
}

/// Fence a `call-notice:` dispatch immediately before handing it to the worker.
/// Flushes any pending authoritative non-delivery release first, resolves any
/// prior ambiguous claim commit (Finding 5), then stamps `dispatch_started_at_ms`
/// and `dispatch_command_id` scoped to `(session_id, completion_id)`.
///
/// The actor of a session took its notice in the commit that sends it, so there is
/// nothing to claim. It waits like all others while the notices move.
pub async fn before_notice_dispatch(
    state: &AppState,
    session_id: &str,
    cmid: Option<&str>,
) -> DispatchGate {
    if state.hub.sends_actor_prompt(session_id) && cmid.is_some_and(is_runtime_ledger_notice_cmid) {
        let moving = (state.store.as_ref()).is_some_and(|store| !store.notices_go_on());
        return if moving {
            wait_for("completion notices are being moved")
        } else {
            DispatchGate::Proceed(None)
        };
    }
    before_notice_dispatch_in(&state.hub, state.store.as_ref(), session_id, cmid).await
}

fn wait_for(what: &str) -> DispatchGate {
    DispatchGate::Requeue(format!(
        "{}{what}",
        super::super::session_maintenance::WAIT_PREFIX
    ))
}

async fn before_notice_dispatch_in(
    hub: &Hub,
    store: Option<&Store>,
    session_id: &str,
    cmid: Option<&str>,
) -> DispatchGate {
    let Some(completion_id) = cmid.filter(|id| is_runtime_ledger_notice_cmid(id)) else {
        return DispatchGate::Proceed(None);
    };
    let _commit_guard = hub.pending_commit_lock(session_id).await;
    if store.is_some_and(|store| !store.notices_go_on()) {
        return wait_for("completion notices are being moved");
    }
    if hub.is_notice_withdrawing(session_id, completion_id)
        || hub.is_result_relay_reserved(session_id, completion_id)
    {
        return wait_for("completion notice settlement in progress");
    }
    let Some(store) = store else {
        if hub
            .pending_result_consumption(session_id, completion_id)
            .is_some()
        {
            return DispatchGate::DropDuplicate;
        }
        return DispatchGate::Proceed(None);
    };
    if let Some(gate) = moved::gate(hub, store, session_id, completion_id).await {
        return gate;
    }
    if let Some(gate) =
        flush_pending_result_consumption_before_dispatch(hub, store, session_id, completion_id)
            .await
    {
        return gate;
    }
    let mut stamp = now_ms();
    if let Some((previous_stamp, previous_cmd)) =
        hub.take_pending_notice_release(session_id, completion_id)
    {
        if let Err(error) = store
            .clear_call_notice_dispatching(
                session_id,
                completion_id,
                Some(previous_stamp),
                Some(&previous_cmd),
                stamp,
            )
            .await
        {
            hub.restore_pending_notice_release(
                session_id,
                completion_id,
                previous_stamp,
                previous_cmd,
            );
            tracing::warn!(
                session_id,
                completion_id,
                %error,
                "deferring call completion notice dispatch while clearing prior non-delivery claim"
            );
            return DispatchGate::Requeue(format!(
                "{}durable completion notice store unavailable: {error}",
                super::super::session_maintenance::WAIT_PREFIX
            ));
        }
        stamp = stamp.max(previous_stamp.saturating_add(1));
    }
    let Some(_claim_guard) = hub.try_begin_notice_claim_guard(session_id, completion_id) else {
        return wait_for("completion notice settlement in progress");
    };
    // Round 2 #10: reuse any prior ambiguous `dispatch_command_id` directly in
    // `begin_call_notice_dispatch`, which is idempotent on `command_id` under
    // the SQL row lock (no unlocked SELECT readback racing an in-flight first tx).
    // Never let a pre-S3 foreign client row sharing a reserved S3 notice prefix
    // claim the genuine ledger row (e.g., after a crash between insert and rebind).
    if matches!(
        NoticeKind::from_cmid(completion_id),
        Some(NoticeKind::Peer | NoticeKind::Approval)
    ) && hub.has_foreign_queued_cmid(session_id, completion_id)
        && !hub.has_trusted_queued_cmid(session_id, completion_id)
    {
        return DispatchGate::Proceed(None);
    }
    let (command_id, reusing_ambiguous) =
        match hub.peek_ambiguous_notice_claim(session_id, completion_id) {
            Some((ambiguous_cmd, _)) => (ambiguous_cmd, true),
            None => (new_dispatch_command_id(), false),
        };
    match store
        .begin_call_notice_dispatch(session_id, completion_id, &command_id, stamp)
        .await
    {
        Ok(DispatchClaim::Claimed(claimed)) => {
            finish_notice_claim_or_release(
                hub,
                store,
                session_id,
                completion_id,
                claimed,
                command_id,
            )
            .await
        }
        Ok(DispatchClaim::Untracked) => {
            if reusing_ambiguous {
                hub.clear_ambiguous_notice_claim(session_id, completion_id);
            }
            adopt_legacy_queued_notice_before_dispatch(
                hub,
                store,
                session_id,
                completion_id,
                command_id,
                stamp,
            )
            .await
        }
        Ok(DispatchClaim::AlreadyHandled(existing)) => {
            if reusing_ambiguous {
                hub.clear_ambiguous_notice_claim(session_id, completion_id);
            }
            tracing::debug!(
                session_id,
                completion_id,
                state = existing.code(),
                "skipping duplicate call completion notice dispatch"
            );
            DispatchGate::DropDuplicate
        }
        Err(error) => {
            hub.record_ambiguous_notice_claim(session_id, completion_id, command_id, stamp);
            tracing::warn!(
                session_id,
                completion_id,
                %error,
                "deferring call completion notice dispatch because durable store is unavailable"
            );
            DispatchGate::Requeue(format!(
                "{}durable completion notice store unavailable: {error}",
                super::super::session_maintenance::WAIT_PREFIX
            ))
        }
    }
}

/// Atomically transition a SQL `Claimed` result into an active in-memory claim,
/// or release the SQL claim and requeue if a `calls.result` relay reservation,
/// pending result consumption, or withdrawal claimed ownership concurrently.
async fn finish_notice_claim_or_release(
    hub: &Hub,
    store: &Store,
    session_id: &str,
    completion_id: &str,
    claimed: i64,
    command_id: String,
) -> DispatchGate {
    if hub.try_record_notice_claim(session_id, completion_id, claimed, command_id.clone()) {
        return DispatchGate::Proceed(Some(NoticeDispatchToken {
            stamp: claimed,
            command_id,
        }));
    }
    if let Err(error) = store
        .clear_call_notice_dispatching(
            session_id,
            completion_id,
            Some(claimed),
            Some(&command_id),
            now_ms(),
        )
        .await
    {
        hub.restore_pending_notice_release(session_id, completion_id, claimed, command_id);
        tracing::warn!(
            session_id,
            completion_id,
            %error,
            "deferred clearing raced completion notice claim after result settlement fence"
        );
    }
    DispatchGate::Requeue(format!(
        "{}completion notice settlement in progress",
        super::super::session_maintenance::WAIT_PREFIX
    ))
}

/// Adopt a verified pre-2A queued completion notice into `managed_call_notices`
/// before dispatch, checking Hub's in-memory transcript log first and then
/// running `adopt_legacy_call_notice_atomic` in one serialized SQL transaction
/// (Round 2 #11).
async fn adopt_legacy_queued_notice_before_dispatch(
    hub: &Hub,
    store: &Store,
    session_id: &str,
    completion_id: &str,
    command_id: String,
    stamp: i64,
) -> DispatchGate {
    // The S3 ledgers never trust the hub's prefix-keyed transcript echo: a
    // client message that reused the prefix must not suppress a notice.
    match NoticeKind::from_cmid(completion_id) {
        Some(NoticeKind::Peer) => {
            return s3::adopt_peer_before_dispatch(
                hub,
                store,
                session_id,
                completion_id,
                command_id,
                stamp,
            )
            .await;
        }
        // S1 never produced `approval-notice:` rows; they are always ledger-born.
        Some(NoticeKind::Approval) => return DispatchGate::Proceed(None),
        _ => {}
    }
    if hub.has_echoed_cmid(session_id, completion_id) {
        return DispatchGate::DropDuplicate;
    }
    match NoticeKind::from_cmid(completion_id) {
        Some(
            NoticeKind::BackgroundCommand
            | NoticeKind::Subagent
            | NoticeKind::Swarm
            | NoticeKind::Workflow,
        ) => {
            return DispatchGate::DropDuplicate;
        }
        Some(NoticeKind::Call) => {}
        Some(NoticeKind::Peer | NoticeKind::Approval) | None => return DispatchGate::Proceed(None),
    }
    let Some(call_id) = completion_id.strip_prefix(CALL_NOTICE_PREFIX) else {
        return DispatchGate::Proceed(None);
    };
    let record = match store.managed_call(session_id, call_id).await {
        Ok(Some(record))
            if record.state.terminal() && super::wait_observation::wants_notice(&record) =>
        {
            record
        }
        Ok(_) => return DispatchGate::Proceed(None),
        Err(error) => {
            return DispatchGate::Requeue(format!(
                "{}durable completion notice lookup unavailable: {error}",
                super::super::session_maintenance::WAIT_PREFIX
            ));
        }
    };
    // Round 3 #12: re-check Hub's in-memory transcript log AFTER the async
    // ledger lookup so an echo that arrived while awaiting `managed_call`
    // vetoes adoption before writing an `enqueued` claim.
    if hub.has_echoed_cmid(session_id, completion_id) {
        return DispatchGate::DropDuplicate;
    }
    match store
        .adopt_legacy_call_notice_atomic(
            session_id,
            &record.call_id,
            completion_id,
            &command_id,
            stamp,
        )
        .await
    {
        Ok(LegacyAdoptionOutcome::Claimed(claimed)) => {
            // Round 3 #12: if an echo arrived in Hub while the SQL adoption
            // transaction ran (still buffered in the FIFO store writer), veto
            // handoff immediately and release the fresh dispatch stamp so the
            // buffered event batch promotes the row without a duplicate turn.
            if hub.has_echoed_cmid(session_id, completion_id) {
                let _ = store
                    .clear_call_notice_dispatching(
                        session_id,
                        completion_id,
                        Some(claimed),
                        Some(&command_id),
                        now_ms(),
                    )
                    .await;
                return DispatchGate::DropDuplicate;
            }
            finish_notice_claim_or_release(
                hub,
                store,
                session_id,
                completion_id,
                claimed,
                command_id,
            )
            .await
        }
        Ok(LegacyAdoptionOutcome::SettledFromEvidence) => DispatchGate::DropDuplicate,
        Ok(LegacyAdoptionOutcome::AlreadyExists) => {
            match store
                .begin_call_notice_dispatch(session_id, completion_id, &command_id, stamp)
                .await
            {
                Ok(DispatchClaim::Claimed(claimed)) => {
                    if hub.has_echoed_cmid(session_id, completion_id) {
                        let _ = store
                            .clear_call_notice_dispatching(
                                session_id,
                                completion_id,
                                Some(claimed),
                                Some(&command_id),
                                now_ms(),
                            )
                            .await;
                        return DispatchGate::DropDuplicate;
                    }
                    finish_notice_claim_or_release(
                        hub,
                        store,
                        session_id,
                        completion_id,
                        claimed,
                        command_id,
                    )
                    .await
                }
                Ok(DispatchClaim::AlreadyHandled(_)) => DispatchGate::DropDuplicate,
                Ok(DispatchClaim::Untracked) => DispatchGate::Proceed(None),
                Err(error) => {
                    hub.record_ambiguous_notice_claim(session_id, completion_id, command_id, stamp);
                    DispatchGate::Requeue(format!(
                        "{}durable completion notice store unavailable: {error}",
                        super::super::session_maintenance::WAIT_PREFIX
                    ))
                }
            }
        }
        Err(error) => {
            hub.record_ambiguous_notice_claim(session_id, completion_id, command_id, stamp);
            DispatchGate::Requeue(format!(
                "{}durable completion notice adoption unavailable: {error}",
                super::super::session_maintenance::WAIT_PREFIX
            ))
        }
    }
}

/// Release the exact dispatch stamp and command ID when handing the prompt to
/// the worker failed synchronously before leaving the Controller.
pub async fn after_notice_dispatch_error(
    state: &AppState,
    session_id: &str,
    cmid: Option<&str>,
    claim_token: Option<&NoticeDispatchToken>,
) {
    after_notice_dispatch_error_in(
        &state.hub,
        state.store.as_ref(),
        session_id,
        cmid,
        claim_token,
    )
    .await;
}

async fn after_notice_dispatch_error_in(
    hub: &Hub,
    store: Option<&Store>,
    session_id: &str,
    cmid: Option<&str>,
    claim_token: Option<&NoticeDispatchToken>,
) {
    let Some(completion_id) = cmid.filter(|id| is_runtime_ledger_notice_cmid(id)) else {
        return;
    };
    hub.clear_notice_claim(session_id, completion_id);
    let Some(store) = store else {
        return;
    };
    let Some(token) = claim_token else {
        return;
    };
    if let Err(error) = store
        .clear_call_notice_dispatching(
            session_id,
            completion_id,
            Some(token.stamp),
            Some(&token.command_id),
            now_ms(),
        )
        .await
    {
        // Retain the exact `(stamp, command_id)` so the next drain clears it before re-claiming.
        hub.restore_pending_notice_release(
            session_id,
            completion_id,
            token.stamp,
            token.command_id.clone(),
        );
        tracing::warn!(
            session_id,
            completion_id,
            %error,
            "failed to clear call completion notice dispatch stamp after send failure"
        );
    }
}

/// Filter out already-settled (`consumed` or `unknown`) `call-notice:` rows
/// from restored session queues before the Hub or dispatcher ever sees them,
/// and persist the pruned queue so a subsequent restart stays clean.
pub async fn prune_settled_restored_notices(
    store: &Store,
    restored: &mut [crate::core::RestoredSession],
) {
    for session in restored {
        let mut retained = Vec::with_capacity(session.queue.len());
        let mut changed = false;
        for msg in session.queue.drain(..) {
            let drop_settled = if let Some(cmid) = msg
                .cmid
                .as_deref()
                .filter(|id| is_runtime_ledger_notice_cmid(id))
            {
                let trusted_s3 = match NoticeKind::from_cmid(cmid) {
                    Some(kind @ (NoticeKind::Peer | NoticeKind::Approval)) => matches!(
                        &msg.origin,
                        Some(crate::prompt_origin::DeliveryOrigin::Cowboy { source })
                            if kind.cowboy_sources().contains(&source.as_str())
                    ),
                    _ => true,
                };
                if !trusted_s3 {
                    false
                } else {
                    matches!(
                        store
                            .call_notice_by_parent_completion_id(&session.meta.id, cmid)
                            .await,
                        Ok(Some(delivery))
                            if matches!(
                                delivery.state,
                                NoticeDeliveryState::Consumed | NoticeDeliveryState::Unknown
                            )
                    )
                }
            } else {
                false
            };
            if drop_settled {
                changed = true;
            } else {
                retained.push(msg);
            }
        }
        session.queue = retained;
        // Legacy Controllers could park a notice in drafts with its reserved
        // `call-notice:` cmid intact; strip it on restore so draft activation
        // submits it as an ordinary user prompt rather than dropping it.
        for draft in &mut session.drafts {
            if draft
                .cmid
                .as_deref()
                .is_some_and(crate::agent_model::is_runtime_reserved_notice_cmid)
            {
                draft.cmid = None;
                changed = true;
            }
        }
        if changed {
            let _ = store
                .update_pending(&session.meta.id, &session.queue, &session.drafts)
                .await;
        }
    }
}

/// Reconcile unsettled approval outcome notices (called from the periodic
/// approval sweep and on live enqueue retries).
pub(in crate::server::managed_calls) async fn recover_approval_notices(hub: &Hub, store: &Store) {
    let _ = s3::recover_kind(hub, store, NoticeKind::Approval).await;
}

/// Reconcile and recover unsettled completion notices after Controller start.
pub async fn recover(state: &AppState, store: &Store) {
    let mut needs_ledger_retry = recover_in(&state.hub, store).await;
    // A `dispatch_unconfirmed` notice with no in-flight prompt and no live
    // worker epoch can never be confirmed: retire it. Also retry unsettled
    // ledger reconciliation when an earlier pass hit transient store/enqueue
    // failures or Machines had not yet settled.
    let mut shutdown = state.shutdown.clone();
    for attempt in 0..IRRECOVERABLE_SWEEPS {
        let deferred_retire = s3::retire_irrecoverable(state, store).await;
        if !needs_ledger_retry && deferred_retire == 0 {
            break;
        }
        if attempt + 1 < IRRECOVERABLE_SWEEPS {
            tokio::select! {
                _ = shutdown.wait_for(|stopping| *stopping) => return,
                () = tokio::time::sleep(IRRECOVERABLE_SWEEP_INTERVAL) => {}
            }
            if needs_ledger_retry {
                needs_ledger_retry = recover_in(&state.hub, store).await;
            }
        }
    }
}

pub async fn recover_in(hub: &Hub, store: &Store) -> bool {
    // 1. Prune already-settled notices lingering in restored Hub queues before dispatch.
    //    Hold the per-session commit lock across delivery lookup and exact row_id
    //    removal so a concurrent `UndeliveredPrompt` reopen can never be deleted.
    for (parent, completion_id) in hub.queued_call_notices() {
        let _commit_guard = hub.pending_commit_lock(&parent).await;
        if hub.is_notice_withdrawing(&parent, &completion_id)
            || hub.is_notice_claiming(&parent, &completion_id)
        {
            continue;
        }
        // Never prune a foreign client row under a reserved S3 prefix.
        if matches!(
            NoticeKind::from_cmid(&completion_id),
            Some(NoticeKind::Peer | NoticeKind::Approval)
        ) && !hub.has_trusted_queued_cmid(&parent, &completion_id)
        {
            continue;
        }
        let Some(row_id) = hub.queued_row_id_by_cmid(&parent, &completion_id) else {
            continue;
        };
        if let Ok(Some(delivery)) = store
            .call_notice_by_parent_completion_id(&parent, &completion_id)
            .await
            && matches!(
                delivery.state,
                NoticeDeliveryState::Consumed | NoticeDeliveryState::Unknown
            )
        {
            let _ = hub.remove_queued_by_id_if_cmid(&parent, &row_id, &completion_id);
        }
    }

    // The actors have them: the same decisions, and nothing goes to the Hub.
    match store.notices_tell_themselves().await {
        Ok(false) => {}
        Ok(true) => return moved::recover(hub, store).await,
        Err(error) => {
            tracing::warn!(%error, "notice recovery unavailable");
            return true;
        }
    }

    // 2. Keyset-page through all unsettled and promotable-unknown notices so
    //    older paused/held parents can never starve later notices.
    let mut cursor: Option<(i64, String)> = None;
    let mut call_recovery_failed = false;
    loop {
        let after = cursor.as_ref().map(|(ts, id)| (*ts, id.as_str()));
        let page = match store
            .unsettled_call_notices_page(after, RECOVERY_PAGE_SIZE)
            .await
        {
            Ok(page) => page,
            Err(error) => {
                tracing::warn!(%error, "managed call notice recovery unavailable");
                call_recovery_failed = true;
                break;
            }
        };
        let page_len = page.len();
        if let Some(last) = page.last() {
            cursor = Some((last.created_at_ms, last.completion_id.clone()));
        }
        for notice in page {
            if reconcile_one_notice(hub, store, notice).await {
                call_recovery_failed = true;
            }
        }
        if i64::try_from(page_len).unwrap_or(0) < RECOVERY_PAGE_SIZE {
            break;
        }
    }

    // 3. The S3 peer and approval ledgers reconcile through the same path,
    //    plus the roll-forward rules for rows an S1 Controller handled.
    call_recovery_failed | s3::recover_ledgers(hub, store).await
}

/// Reconciles one notice. Returns `true` when a transient store read failed
/// and another recovery pass should retry this notice.
async fn reconcile_one_notice(hub: &Hub, store: &Store, mut notice: CallNoticeDelivery) -> bool {
    // An actor queues its notices itself and says what became of them.
    let open = notice.state != NoticeDeliveryState::Unknown;
    match hub.work_owner(&notice.parent_session_id) {
        WorkOwner::Actor if open => return false,
        WorkOwner::Nobody if open => return true,
        _ => {}
    }
    for _ in 0..MAX_CONFLICT_RETRIES {
        if hub.is_notice_withdrawing(&notice.parent_session_id, &notice.completion_id)
            || hub.is_notice_claiming(&notice.parent_session_id, &notice.completion_id)
        {
            return false;
        }
        let now = now_ms();
        let evidence = match store
            .call_notice_echo_outcome(&notice.parent_session_id, &notice.completion_id)
            .await
        {
            Ok(evidence) => evidence,
            Err(error) => {
                tracing::warn!(
                    completion_id = %notice.completion_id,
                    %error,
                    "failed to inspect durable echo for unsettled call notice"
                );
                return true;
            }
        };
        let live = LiveNotice {
            hub,
            notice: &notice,
        };
        let action = decision::settle(&notice, evidence, &live);
        let outcome = carry_out(hub, store, &notice, action, now).await;
        match outcome {
            Transition::Done => return false,
            Transition::Retry => return true,
            Transition::Conflict => {}
        }
        match store
            .call_notice_by_parent_completion_id(&notice.parent_session_id, &notice.completion_id)
            .await
        {
            Ok(Some(refreshed)) if refreshed.state != NoticeDeliveryState::Consumed => {
                notice = refreshed;
            }
            Ok(_) => return false,
            Err(_) => return true,
        }
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::server) enum Transition {
    Done,
    Conflict,
    Retry,
}

struct LiveNotice<'a> {
    hub: &'a Hub,
    notice: &'a CallNoticeDelivery,
}

impl decision::Live for LiveNotice<'_> {
    fn parent_busy(&self) -> bool {
        matches!(
            self.hub.status(&self.notice.parent_session_id),
            Some(Status::Busy | Status::Starting)
        )
    }

    fn parent_gone(&self) -> bool {
        self.hub
            .session_info(&self.notice.parent_session_id)
            .is_none_or(|info| info.meta.closing)
    }

    fn owns_claim(&self, stamp: i64) -> bool {
        let (parent, id) = (&self.notice.parent_session_id, &self.notice.completion_id);
        self.hub.is_notice_claiming(parent, id)
            || self.hub.owns_notice_claim(
                parent,
                id,
                stamp,
                self.notice.dispatch_command_id.as_deref(),
            )
    }
}

async fn carry_out(
    hub: &Hub,
    store: &Store,
    notice: &CallNoticeDelivery,
    action: decision::Action,
    now: i64,
) -> Transition {
    use decision::Action;
    let (parent, id) = (&notice.parent_session_id, &notice.completion_id);
    match action {
        Action::Leave => {}
        Action::DropCopy => {
            let _ = hub.remove_queued_by_cmid(parent, id);
        }
        Action::Consume { echo_seq } => {
            if let Err(error) = store
                .mark_call_notice_consumed(parent, id, "turn_completed", Some(echo_seq), now)
                .await
            {
                tracing::warn!(
                    completion_id = %id,
                    %error,
                    "failed to mark echoed notice consumed; will retry recovery"
                );
                return Transition::Retry;
            }
            let _ = hub.remove_queued_by_cmid(parent, id);
        }
        Action::Accept { echo_seq } => {
            return transition_accepted_if(hub, store, notice, echo_seq, now).await;
        }
        Action::Unknown {
            reason,
            echo_seq,
            drop_copy,
        } => {
            return transition_unknown_if(hub, store, notice, reason, echo_seq, now, drop_copy)
                .await;
        }
        Action::Deliver => return deliver_unclaimed(hub, store, notice, now).await,
    }
    Transition::Done
}

async fn deliver_unclaimed(
    hub: &Hub,
    store: &Store,
    notice: &CallNoticeDelivery,
    now: i64,
) -> Transition {
    if NoticeKind::from_cmid(&notice.completion_id).is_some_and(NoticeKind::rebindable) {
        return s3::reconcile_unclaimed(hub, store, notice, now).await;
    }
    if hub.has_queued_cmid(&notice.parent_session_id, &notice.completion_id) {
        let _ = hub.wake_queued_call_notice(&notice.parent_session_id, &notice.completion_id);
    } else if let Ok(Some(record)) = store
        .managed_call(&notice.parent_session_id, &notice.call_id)
        .await
        && record.state.terminal()
    {
        super::runner::outcome::notify_parent_in(hub, Some(store), &record).await;
    }
    Transition::Done
}

/// Apply a conditional recovery transition to `accepted`.
pub(in crate::server) async fn transition_accepted_if(
    hub: &Hub,
    store: &Store,
    notice: &CallNoticeDelivery,
    echo_seq: u64,
    now: i64,
) -> Transition {
    let _commit_guard = hub.pending_commit_lock(&notice.parent_session_id).await;
    if hub.is_notice_withdrawing(&notice.parent_session_id, &notice.completion_id)
        || hub.is_notice_claiming(&notice.parent_session_id, &notice.completion_id)
    {
        return Transition::Done;
    }
    let row_id = hub.queued_row_id_by_cmid(&notice.parent_session_id, &notice.completion_id);
    match store
        .mark_call_notice_accepted_if(
            &notice.parent_session_id,
            &notice.completion_id,
            notice.state,
            notice.dispatch_started_at_ms,
            notice.echo_seq,
            echo_seq,
            now,
        )
        .await
    {
        Ok(true) => {
            if let Some(id) = row_id.as_deref() {
                let _ = hub.remove_queued_by_id_if_cmid(
                    &notice.parent_session_id,
                    id,
                    &notice.completion_id,
                );
            }
            Transition::Done
        }
        Ok(false) => Transition::Conflict,
        Err(error) => {
            tracing::warn!(
                completion_id = %notice.completion_id,
                %error,
                "conditional recovery acceptance failed"
            );
            Transition::Retry
        }
    }
}

/// Apply a conditional recovery transition to `unknown`.
pub(in crate::server) async fn transition_unknown_if(
    hub: &Hub,
    store: &Store,
    notice: &CallNoticeDelivery,
    reason: &str,
    new_echo_seq: Option<u64>,
    now: i64,
    remove_queued_on_success: bool,
) -> Transition {
    let _commit_guard = hub.pending_commit_lock(&notice.parent_session_id).await;
    if hub.is_notice_withdrawing(&notice.parent_session_id, &notice.completion_id)
        || hub.is_notice_claiming(&notice.parent_session_id, &notice.completion_id)
    {
        return Transition::Done;
    }
    if reason == "dispatch_unconfirmed"
        && let Some(stamp) = notice.dispatch_started_at_ms
        && hub.owns_notice_claim(
            &notice.parent_session_id,
            &notice.completion_id,
            stamp,
            notice.dispatch_command_id.as_deref(),
        )
    {
        return Transition::Done;
    }
    let row_id = remove_queued_on_success
        .then(|| hub.queued_row_id_by_cmid(&notice.parent_session_id, &notice.completion_id))
        .flatten();
    match store
        .mark_call_notice_unknown_if(
            &notice.parent_session_id,
            &notice.completion_id,
            notice.state,
            notice.dispatch_started_at_ms,
            notice.echo_seq,
            reason,
            new_echo_seq,
            now,
        )
        .await
    {
        Ok(true) => {
            if let Some(id) = row_id.as_deref() {
                let _ = hub.remove_queued_by_id_if_cmid(
                    &notice.parent_session_id,
                    id,
                    &notice.completion_id,
                );
            }
            Transition::Done
        }
        Ok(false) => Transition::Conflict,
        Err(error) => {
            tracing::warn!(
                completion_id = %notice.completion_id,
                %error,
                "conditional recovery transition failed"
            );
            Transition::Retry
        }
    }
}

/// Wake dormant (`Exited`) parents whose queue head is an unsettled
/// `call-notice:` targeting a Machine whose runtime just connected.
pub async fn wake_notices_for_machine(hub: &Hub, store: Option<&Store>, machine_id: &str) {
    if let Some(store) = store {
        crate::remote_runtime::reconcile_deferred_undelivered_notices_for_machine(
            hub, store, machine_id,
        )
        .await;
    }
    for meta in hub.session_list() {
        let target_matches = meta.machine_id == machine_id
            || meta
                .execution_binding
                .as_ref()
                .and_then(|binding| binding.decode().ok())
                .is_some_and(|binding| binding.environment.machine_id == machine_id);
        if !target_matches {
            continue;
        }
        hub.machine_returned_for_notices(&meta.id);
        if hub.is_actor_session(&meta.id) {
            // A session of Claude that runs gets no other way to send.
            if meta.status == Status::Exited || meta.provider != "claude-code" {
                hub.wake_notice_of_actor(&meta.id);
            }
            continue;
        }
        if meta.status != Status::Exited {
            continue;
        }
        let Some(completion_id) = hub.queue_head_call_notice(&meta.id) else {
            continue;
        };
        if hub.is_result_relay_reserved(&meta.id, &completion_id) {
            continue;
        }
        if let Some(call_id) = hub.pending_result_consumption(&meta.id, &completion_id) {
            if let Some(store) = store
                && store
                    .mark_call_notice_consumed_for_result_read(
                        &meta.id,
                        &call_id,
                        &completion_id,
                        now_ms(),
                    )
                    .await
                    .is_ok()
            {
                let _commit_guard = hub.pending_commit_lock(&meta.id).await;
                hub.clear_pending_result_consumption(&meta.id, &completion_id);
                if let Some(row_id) = hub.queued_row_id_by_cmid(&meta.id, &completion_id) {
                    let _ = hub.remove_queued_by_id_if_cmid(&meta.id, &row_id, &completion_id);
                }
            }
            continue;
        }
        let has_pending_release = hub.has_pending_notice_release(&meta.id, &completion_id)
            || hub.has_ambiguous_notice_claim(&meta.id, &completion_id);
        if let Some(store) = store
            && let Ok(Some(delivery)) = store
                .call_notice_by_parent_completion_id(&meta.id, &completion_id)
                .await
            && (delivery.state != NoticeDeliveryState::Enqueued
                || (delivery.dispatch_started_at_ms.is_some() && !has_pending_release))
        {
            continue;
        }
        let _ = hub.wake_queued_call_notice(&meta.id, &completion_id);
    }
}

/// Gateway `Action::Result` handler (keeps `coordinator.rs` within structure
/// budget). Direct Machine gateway `Action::Result` is intentionally
/// read-only (non-consuming): without a wire-level post-delivery receipt from
/// the local CLI caller, consuming the completion notice when buffering onto
/// the WebSocket channel could lose a notice on transport drop (Round 2 #3).
/// Callers reading via `cowboy.calls.result(...)` (`cowboy_read`) settle
/// `consumed("result_read")` after authorized sandbox write+flush.
pub async fn dispatch_result_action(
    state: &AppState,
    ledger: &crate::managed_calls::service::Ledger,
    call_id: &str,
) -> serde_json::Value {
    match ledger.inspect(call_id).await {
        Ok(Some(record)) if record.state.terminal() => {
            let mut value = super::runner::outcome::envelope_with_notice(state, &record).await;
            value["result"] = record.result.clone().unwrap_or(serde_json::Value::Null);
            value
        }
        Ok(Some(record)) => {
            let mut value = super::runner::outcome::envelope_with_notice(state, &record).await;
            let call_state = std::mem::replace(&mut value["state"], serde_json::json!("error"));
            value["error"] = serde_json::json!({
                "code": "not_ready",
                "admission": "accepted",
                "call_state": call_state,
            });
            value
        }
        Ok(None) => serde_json::json!({
            "schema": 1,
            "state": "error",
            "error": { "code": "not_found", "admission": "not_submitted" },
        }),
        Err(_) => super::coordinator::ledger_unavailable(),
    }
}

/// Stage a terminal Call result for broker relay: validate windowing, attach
/// the current `notice_delivery`, and reserve exact wire bytes against `budget`
/// WITHOUT committing durable notice consumption yet. Consumption runs in
/// [`commit_windowed_result`] ONLY AFTER final authorization and sandbox write
/// succeed (Finding 4).
pub async fn prepare_windowed_result<F>(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &crate::managed_calls::service::Ledger,
    call_id: &str,
    budget: &matrix_codeact_runtime::CallBudget<'_>,
    window: F,
) -> Result<serde_json::Value, String>
where
    F: FnOnce(&mut serde_json::Value) -> Result<(), String>,
{
    if super::super::superagent::restricted(state, meta).await? {
        return Err("superagent_scope_denied".to_owned());
    }
    let (mut value, reservation) =
        prepare_windowed_result_in(state.store.as_ref(), ledger, call_id, Some(budget), window)
            .await?;
    super::waiting_for::add_to_pending(state, ledger, call_id, &mut value).await;
    if let Some(reservation) = reservation {
        reservation.commit();
    }
    Ok(value)
}

/// Validate and window a terminal Call result before durably marking its
/// completion notice consumed, so a refused read (such as
/// `text_window_required`) never withdraws the notice and a failed durable
/// receipt never acknowledges consumption.
pub async fn read_windowed_result<F>(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &crate::managed_calls::service::Ledger,
    call_id: &str,
    budget: Option<&matrix_codeact_runtime::CallBudget<'_>>,
    window: F,
) -> Result<serde_json::Value, String>
where
    F: FnOnce(&mut serde_json::Value) -> Result<(), String>,
{
    if super::super::superagent::restricted(state, meta).await? {
        return Err("superagent_scope_denied".to_owned());
    }
    let mut value = read_windowed_result_in(
        &state.hub,
        state.store.as_ref(),
        ledger,
        call_id,
        budget,
        window,
    )
    .await?;
    if value.get("state").and_then(serde_json::Value::as_str) != Some("error") {
        super::leased::result_read(state, &ledger.placement().parent_session_id, call_id).await;
    }
    super::waiting_for::add_to_pending(state, ledger, call_id, &mut value).await;
    Ok(value)
}

pub async fn read_windowed_result_in<F>(
    hub: &Hub,
    store: Option<&Store>,
    ledger: &crate::managed_calls::service::Ledger,
    call_id: &str,
    budget: Option<&matrix_codeact_runtime::CallBudget<'_>>,
    window: F,
) -> Result<serde_json::Value, String>
where
    F: FnOnce(&mut serde_json::Value) -> Result<(), String>,
{
    let (mut value, reservation) =
        prepare_windowed_result_in(store, ledger, call_id, budget, window).await?;
    if value.get("state").and_then(serde_json::Value::as_str) == Some("error") {
        return Ok(value);
    }
    if budget.is_some_and(matrix_codeact_runtime::CallBudget::is_closed) {
        return Err("budget_exceeded".to_owned());
    }
    let record = match ledger.inspect(call_id).await {
        Ok(Some(record)) if record.state.terminal() => record,
        Ok(Some(_)) => return Ok(value),
        Ok(None) => return Err("not_found".to_owned()),
        Err(_) => return Err("unavailable".to_owned()),
    };
    commit_windowed_result_in(hub, store, &record).await?;
    if super::wait_observation::wants_notice(&record)
        && let Some(store) = store
        && let Ok(Some(delivery)) = store
            .call_notice_delivery(&record.placement.parent_session_id, &record.call_id)
            .await
    {
        value["notice_delivery"] = serde_json::json!(delivery);
    }
    if let Some(reservation) = reservation {
        reservation.commit();
    }
    Ok(value)
}

async fn prepare_windowed_result_in<'a, F>(
    store: Option<&Store>,
    ledger: &crate::managed_calls::service::Ledger,
    call_id: &str,
    budget: Option<&'a matrix_codeact_runtime::CallBudget<'a>>,
    window: F,
) -> Result<
    (
        serde_json::Value,
        Option<matrix_codeact_runtime::ReplyReservation<'a>>,
    ),
    String,
>
where
    F: FnOnce(&mut serde_json::Value) -> Result<(), String>,
{
    match ledger.inspect(call_id).await {
        Ok(Some(record)) if record.state.terminal() => {
            let mut result = record.result.clone().unwrap_or(serde_json::Value::Null);
            window(&mut result)?;
            let mut value = super::coordinator::envelope(&record);
            value["result"] = result;
            if let Some(object) = value.as_object_mut() {
                object.remove("schema");
                object.remove("next");
            }
            if super::wait_observation::wants_notice(&record)
                && let Some(store) = store
                && let Ok(Some(delivery)) = store
                    .call_notice_delivery(&record.placement.parent_session_id, &record.call_id)
                    .await
            {
                value["notice_delivery"] = serde_json::json!(delivery);
            }
            let wrapped = serde_json::json!({ "id": u64::MAX, "ok": &value });
            let wire_bytes = serde_json::to_vec(&wrapped)
                .map(|bytes| bytes.len().saturating_add(1))
                .unwrap_or(usize::MAX);
            let reservation = if let Some(budget) = budget {
                Some(budget.reserve(wire_bytes).map_err(str::to_owned)?)
            } else {
                if wire_bytes.saturating_sub(1) > crate::agent_api::MAX_REPLY_BYTES {
                    return Err("reply_too_large".to_owned());
                }
                None
            };
            Ok((value, reservation))
        }
        Ok(Some(record)) => {
            let mut value = super::coordinator::envelope(&record);
            if super::wait_observation::wants_notice(&record)
                && let Some(store) = store
                && let Ok(Some(delivery)) = store
                    .call_notice_delivery(&record.placement.parent_session_id, &record.call_id)
                    .await
            {
                value["notice_delivery"] = serde_json::json!(delivery);
            }
            value["state"] = serde_json::json!("error");
            value["error"] = serde_json::json!({
                "code": "not_ready",
                "admission": "accepted",
                "call_state": record.state.code(),
            });
            if let Some(object) = value.as_object_mut() {
                object.remove("schema");
                object.remove("next");
            }
            Ok((value, None))
        }
        Ok(None) => Err("not_found".to_owned()),
        Err(_) => Err("unavailable".to_owned()),
    }
}

async fn flush_pending_result_consumption_before_dispatch(
    hub: &Hub,
    store: &Store,
    session_id: &str,
    completion_id: &str,
) -> Option<DispatchGate> {
    let call_id = hub.pending_result_consumption(session_id, completion_id)?;
    match store
        .mark_call_notice_consumed_for_result_read(session_id, &call_id, completion_id, now_ms())
        .await
    {
        Ok(()) => {
            hub.clear_pending_result_consumption(session_id, completion_id);
            Some(DispatchGate::DropDuplicate)
        }
        Err(error) => {
            tracing::warn!(
                session_id,
                completion_id,
                %error,
                "deferring call completion notice while flushing deferred result_read consumption"
            );
            Some(DispatchGate::Requeue(format!(
                "{}durable completion notice store unavailable: {error}",
                super::super::session_maintenance::WAIT_PREFIX
            )))
        }
    }
}

/// Spawn bounded post-relay `result_read` settlement retries tracked on `Hub` so
/// settlement survives beyond the CodeAct broker deadline and drains cleanly on
/// shutdown (Round 3 #5).
pub fn spawn_commit_windowed_result(
    state: &std::sync::Arc<AppState>,
    parent_session_id: &str,
    call_id: &str,
    completion_id: &str,
) -> tokio::sync::oneshot::Receiver<Result<(), ()>> {
    let hub = state.hub.clone();
    let store = state.store.clone();
    let reader = std::sync::Arc::clone(state);
    let parent_owned = parent_session_id.to_owned();
    let call_id_owned = call_id.to_owned();
    let completion_owned = completion_id.to_owned();
    let (tx, rx) = tokio::sync::oneshot::channel();
    state.hub.spawn_teardown_requeue(async move {
        let mut last_err = None;
        for (attempt, delay_ms) in [0_u64, 50, 100, 200].into_iter().enumerate() {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }
            let settled = if let Some(store) = store.as_ref() {
                match store.managed_call(&parent_owned, &call_id_owned).await {
                    Ok(Some(record)) if record.state.terminal() => {
                        commit_windowed_result_in(&hub, Some(store), &record).await
                    }
                    Ok(Some(_) | None) => Ok(()),
                    Err(err) => Err(err.to_string()),
                }
            } else {
                Ok(())
            };
            match settled {
                Ok(()) => {
                    super::leased::result_read(&reader, &parent_owned, &call_id_owned).await;
                    hub.clear_pending_result_consumption(&parent_owned, &completion_owned);
                    let _ = tx.send(Ok(()));
                    return;
                }
                Err(err) => last_err = Some(err),
            }
        }
        tracing::error!(
            parent_session_id = %parent_owned,
            call_id = %call_id_owned,
            error = ?last_err,
            "failed to durably mark completion notice consumed after relaying calls.result; fenced in Hub for retry before dispatch"
        );
        let _ = tx.send(Err(()));
    });
    rx
}

async fn commit_windowed_result_in(
    hub: &Hub,
    store: Option<&Store>,
    record: &crate::managed_calls::lifecycle::Record,
) -> Result<(), String> {
    super::runner::outcome::on_result_read_in(hub, store, record)
        .await
        .map_err(|_| "unavailable".to_owned())
}
