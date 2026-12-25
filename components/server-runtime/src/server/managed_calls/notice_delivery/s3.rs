//! Runtime side of the S3 peer and approval notice ledgers: trusted-origin
//! adoption of queued S1 rows, S3 → S1 → S3 roll-forward reconciliation of
//! unstamped `enqueued` rows, and retirement of irrecoverable
//! `dispatch_unconfirmed` notices in every ledger.
//!
//! Neither a `session-notice:` / `approval-notice:` cmid prefix nor a
//! prefix-derived transcript origin is trusted: adoption needs a Cowboy queue
//! origin, and echo/dispatch evidence needs an authoritative Cowboy
//! `prompt_dispatches` row of the notice kind.

use super::{
    CallNoticeDelivery, DispatchClaim, DispatchGate, Hub, NoticeKind, Store, decision,
    finish_notice_claim_or_release, now_ms, reconcile_one_notice, transition_unknown_if,
};
use crate::agent_model::is_peer_reminder_cmid;
use crate::core::WorkOwner;
use crate::prompt_origin::DeliveryOrigin;
use crate::server::AppState;
use crate::store::in_flight_prompts::{parse_persisted_in_flight_state, persisted_in_flight_key};
use crate::store::notices::ledger::moves;
use crate::store::{
    IrrecoverableReason, NewPeerNotice, NoticeDispatchProvenance, NoticeLedgerFields,
    PeerNoticeKind, UnconfirmedNotice,
};

const PAGE: i64 = 200;

fn requeue(reason: impl std::fmt::Display) -> DispatchGate {
    DispatchGate::Requeue(format!(
        "{}durable completion notice store unavailable: {reason}",
        crate::server::session_maintenance::WAIT_PREFIX
    ))
}

/// The `notice_kind` a legacy queued `session-notice:` row is adopted as.
fn legacy_kind(cmid: &str) -> PeerNoticeKind {
    let id = cmid
        .strip_prefix(crate::agent_model::PEER_NOTICE_PREFIX)
        .unwrap_or(cmid);
    if id.starts_with("signal-digest:") {
        PeerNoticeKind::SignalDigest
    } else if id.starts_with("wave:") {
        PeerNoticeKind::LegacyWave
    } else if is_peer_reminder_cmid(cmid) {
        PeerNoticeKind::Reminder
    } else {
        PeerNoticeKind::Single
    }
}

/// Adopt a verified S1 queued `session-notice:` row into `peer_notices` and
/// claim it for dispatch. Only a Cowboy-origin queue row is adopted; a
/// client-authored row with the reserved prefix stays an ordinary message.
pub(super) async fn adopt_peer_before_dispatch(
    hub: &Hub,
    store: &Store,
    session_id: &str,
    completion_id: &str,
    command_id: String,
    stamp: i64,
) -> DispatchGate {
    let Some((queue, _)) = hub.durable_pending_snapshot(session_id) else {
        return DispatchGate::Proceed(None);
    };
    let Some(row) = queue
        .into_iter()
        .find(|row| row.cmid.as_deref() == Some(completion_id))
    else {
        return DispatchGate::Proceed(None);
    };
    if !crate::server::peer_notices::durable::is_session_notice_origin(row.origin.as_ref()) {
        return DispatchGate::Proceed(None);
    }
    match store.has_peer_notice_echo(session_id, completion_id).await {
        Ok(true) => return DispatchGate::DropDuplicate,
        Ok(false) => {}
        Err(error) => return requeue(error),
    }
    let provenance = match store
        .notice_dispatch_provenance(session_id, completion_id)
        .await
    {
        Ok(provenance) => provenance,
        Err(error) => return requeue(error),
    };
    let kind = legacy_kind(completion_id);
    let notice = NewPeerNotice {
        completion_id: completion_id.to_owned(),
        parent_session_id: session_id.to_owned(),
        notice_kind: kind,
        membership_available: matches!(kind, PeerNoticeKind::Single | PeerNoticeKind::Reminder),
        member_keys: Vec::new(),
        startup_failure_json: None,
        clear_generation: store
            .session_widget_generation(session_id)
            .await
            .unwrap_or(0),
        notice_text: row.text.clone(),
        now_ms: stamp,
    };
    let inserted = match kind {
        PeerNoticeKind::Reminder => store.insert_peer_reminder_notice(&notice, None).await,
        PeerNoticeKind::SignalDigest => store.insert_signal_digest_notice(&notice, None).await,
        _ => {
            store
                .commit_peer_notice_and_retire_watches(&notice, &[], None)
                .await
        }
    };
    if let Err(error) = inserted {
        return requeue(error);
    }
    if provenance == NoticeDispatchProvenance::Foreign {
        // A client dispatch occupies this cmid: bind a fresh delivery cmid
        // and let the reconciler re-enqueue the copy under it.
        let fresh =
            match crate::server::peer_notices::durable::rebind(store, session_id, completion_id)
                .await
            {
                Ok(fresh) => fresh,
                Err(error) => return requeue(error),
            };
        let (hub, store) = (hub.clone(), store.clone());
        let session = session_id.to_owned();
        let task_hub = hub.clone();
        hub.spawn_teardown_requeue(async move {
            if let Ok(Some(mut delivery)) = store
                .call_notice_by_parent_completion_id(&session, &fresh)
                .await
            {
                delivery.completion_id = fresh;
                reconcile_one_notice(&task_hub, &store, delivery).await;
            }
        });
        return DispatchGate::DropDuplicate;
    }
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
        Ok(DispatchClaim::AlreadyHandled(_)) => DispatchGate::DropDuplicate,
        Ok(DispatchClaim::Untracked) => DispatchGate::Proceed(None),
        Err(error) => {
            hub.record_ambiguous_notice_claim(session_id, completion_id, command_id, stamp);
            requeue(error)
        }
    }
}

/// Whether the recipient's persisted in-flight prompts hold `cmid` with a
/// Cowboy origin of the notice's kind.
async fn in_flight_prompt(store: &Store, parent: &str, cmid: &str) -> anyhow::Result<bool> {
    let value = store.get_setting(&persisted_in_flight_key(parent)).await?;
    let state = parse_persisted_in_flight_state(value.as_ref());
    let Some(kind) = NoticeKind::from_cmid(cmid) else {
        return Ok(false);
    };
    Ok(state.prompts.iter().any(|row| {
        row.prompt.get("cmid").and_then(serde_json::Value::as_str) == Some(cmid)
            && row
                .prompt
                .get("origin")
                .cloned()
                .and_then(|origin| serde_json::from_value::<DeliveryOrigin>(origin).ok())
                .is_some_and(|origin| {
                    matches!(&origin, DeliveryOrigin::Cowboy { source }
                        if kind.cowboy_sources().contains(&source.as_str()))
                })
    }))
}

async fn ledger_text(store: &Store, parent: &str, cmid: &str) -> anyhow::Result<Option<String>> {
    Ok(match NoticeKind::from_cmid(cmid) {
        Some(NoticeKind::Peer) => store
            .peer_notice(parent, cmid)
            .await?
            .map(|row| row.ledger.notice_text),
        Some(NoticeKind::Approval) => store
            .approval_notice(parent, cmid)
            .await?
            .map(|row| row.ledger.notice_text),
        _ => None,
    })
}

/// Re-admit the queue copy of an unclaimed notice once, under `cmid`.
async fn enqueue_copy(hub: &Hub, store: &Store, parent: &str, cmid: &str) {
    let text = match ledger_text(store, parent, cmid).await {
        Ok(Some(text)) => text,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(parent, cmid, %error, "notice re-enqueue could not read its ledger row");
            return;
        }
    };
    let Some(owner) = hub.session_info(parent).map(|info| info.meta.owner_user_id) else {
        return;
    };
    let commit = crate::server::peer_notices::begin_confirmed_notice(hub, parent).await;
    match crate::server::peer_notices::write_confirmed_notice_queue(
        hub,
        &commit,
        owner.as_deref(),
        cmid,
        &text,
    )
    .await
    {
        Ok(row) => {
            drop(commit);
            crate::server::peer_notices::wake_confirmed_notice(hub, parent, &row);
        }
        Err(error) => {
            tracing::warn!(parent, cmid, %error, "notice re-enqueue will retry on the next sweep");
        }
    }
}

/// Bind a fresh delivery cmid (the client dispatch keeps the old one) and
/// move the queue copy, if any, to it.
async fn rebind_and_requeue(hub: &Hub, store: &Store, notice: &CallNoticeDelivery, queued: bool) {
    let parent = &notice.parent_session_id;
    let fresh =
        match crate::server::peer_notices::durable::rebind(store, parent, &notice.completion_id)
            .await
        {
            Ok(fresh) => fresh,
            Err(error) => {
                tracing::warn!(parent, %error, "notice delivery cmid rebind will retry");
                return;
            }
        };
    if queued {
        let _commit = hub.pending_commit_lock(parent).await;
        hub.remove_trusted_queued_by_cmid(parent, &notice.completion_id);
    }
    enqueue_copy(hub, store, parent, &fresh).await;
}

/// Reconcile an `enqueued`, never-claimed peer/approval notice with no echo.
pub(super) async fn reconcile_unclaimed(
    hub: &Hub,
    store: &Store,
    notice: &CallNoticeDelivery,
    now: i64,
) -> super::Transition {
    let (parent, cmid) = (&notice.parent_session_id, &notice.completion_id);
    let queued = hub.has_trusted_queued_cmid(parent, cmid);
    match unclaimed(hub, store, notice, queued).await {
        Ok(known) => carry_out(hub, store, notice, known, queued, now).await,
        Err(error) => {
            tracing::warn!(parent, cmid, %error, "notice dispatch evidence unavailable");
            super::Transition::Retry
        }
    }
}

/// What to do with such a notice. `queued`: its trusted copy is in the queue.
pub(super) async fn unclaimed(
    hub: &Hub,
    store: &Store,
    notice: &CallNoticeDelivery,
    queued: bool,
) -> anyhow::Result<decision::Unclaimed> {
    let (parent, cmid) = (&notice.parent_session_id, &notice.completion_id);
    let foreign_queued = hub.has_foreign_queued_cmid(parent, cmid);
    let provenance = store.notice_dispatch_provenance(parent, cmid).await?;
    if let Some(known) = decision::queued(queued, foreign_queued, provenance) {
        return Ok(known);
    }
    // Absent from `sessions.queue` without a trusted echo: the row was
    // handed to an S1 dispatcher (or its copy pruned) while S3 was down.
    let in_flight = in_flight_prompt(store, parent, cmid).await?;
    let reminder = matches!(
        store.peer_notice(parent, cmid).await,
        Ok(Some(row)) if row.notice_kind == PeerNoticeKind::Reminder
    );
    Ok(decision::missing(provenance, in_flight, reminder))
}

async fn carry_out(
    hub: &Hub,
    store: &Store,
    notice: &CallNoticeDelivery,
    action: decision::Unclaimed,
    queued: bool,
    now: i64,
) -> super::Transition {
    use decision::Unclaimed;
    match action {
        Unclaimed::Leave => {}
        Unclaimed::Rebind => rebind_and_requeue(hub, store, notice, queued).await,
        // An existing row keeps its ID and is confirmed by the acknowledged
        // writer; idle and exited parents both wake.
        Unclaimed::Enqueue => {
            enqueue_copy(hub, store, &notice.parent_session_id, &notice.completion_id).await;
        }
        Unclaimed::Unknown(reason) => {
            return transition_unknown_if(hub, store, notice, reason, None, now, false).await;
        }
    }
    super::Transition::Done
}

/// Reconcile every unsettled peer and approval notice after Controller start.
/// Returns `true` when any page/lookup failed and another sweep should retry.
pub(super) async fn recover_ledgers(hub: &Hub, store: &Store) -> bool {
    let peer = recover_kind(hub, store, NoticeKind::Peer).await;
    let approval = recover_kind(hub, store, NoticeKind::Approval).await;
    peer | approval
}

/// Reconcile unsettled notices for one S3 ledger (`Peer` or `Approval`).
pub(super) async fn recover_kind(hub: &Hub, store: &Store, kind: NoticeKind) -> bool {
    // The actors have them, and `moved` has recovered those that were open.
    match store.notices_tell_themselves().await {
        Ok(false) => {}
        moved => return moved.is_err(),
    }
    let mut needs_retry = false;
    let mut cursor: Option<(i64, String)> = None;
    loop {
        let after = cursor.as_ref().map(|(ts, id)| (*ts, id.as_str()));
        let page: anyhow::Result<Vec<NoticeLedgerFields>> = match kind {
            NoticeKind::Peer => store
                .unsettled_peer_notices_page(after, PAGE)
                .await
                .map(|rows| rows.into_iter().map(|row| row.ledger).collect()),
            _ => store
                .unsettled_approval_notices_page(after, PAGE)
                .await
                .map(|rows| rows.into_iter().map(|row| row.ledger).collect()),
        };
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                tracing::warn!(%error, kind = ?kind, "durable notice recovery unavailable");
                needs_retry = true;
                break;
            }
        };
        let len = page.len();
        if let Some(last) = page.last() {
            cursor = Some((last.created_at_ms, last.completion_id.clone()));
        }
        for ledger in page {
            match hub.work_owner(&ledger.parent_session_id) {
                WorkOwner::Hub => {}
                // `peer_notices::leased` does it.
                WorkOwner::Actor => continue,
                WorkOwner::Nobody => {
                    needs_retry = true;
                    continue;
                }
            }
            let effective = ledger.effective_cmid().to_owned();
            match store
                .call_notice_by_parent_completion_id(&ledger.parent_session_id, &effective)
                .await
            {
                Ok(Some(mut delivery)) => {
                    // Hub queue, echo and claim lookups all key on the
                    // effective delivery cmid.
                    delivery.completion_id = effective;
                    if reconcile_one_notice(hub, store, delivery).await {
                        needs_retry = true;
                    }
                }
                Ok(None) => {}
                Err(_) => needs_retry = true,
            }
            if ledger.state == crate::store::NoticeDeliveryState::Enqueued
                && ledger.dispatch_started_at_ms.is_none()
                && !hub.has_trusted_queued_cmid(&ledger.parent_session_id, ledger.effective_cmid())
            {
                // Re-check once on the next sweep if an unclaimed row still
                // lacks its queue copy after transient enqueue/provenance failures.
                if matches!(
                    store
                        .call_notice_by_parent_completion_id(
                            &ledger.parent_session_id,
                            ledger.effective_cmid(),
                        )
                        .await,
                    Ok(Some(row))
                        if row.state == crate::store::NoticeDeliveryState::Enqueued
                            && row.dispatch_started_at_ms.is_none()
                ) && !matches!(
                    in_flight_prompt(store, &ledger.parent_session_id, ledger.effective_cmid(),)
                        .await,
                    Ok(true)
                ) {
                    needs_retry = true;
                }
            }
        }
        if i64::try_from(len).unwrap_or(0) < PAGE {
            break;
        }
    }
    needs_retry
}

/// Whether `epoch` is provably no longer live for the recipient's worker.
/// `None` while the recipient's Machine runtime has not settled.
fn dispatch_epoch_dead(state: &AppState, parent: &str, epoch: Option<&str>) -> Option<bool> {
    let meta = state.hub.session_info(parent)?.meta;
    if state.hub.session_runtime_reconciliation_pending(parent) {
        return None;
    }
    // Workers live on the session's runtime Machine (`meta.machine_id`),
    // never the split execution Machine (`binding.environment.machine_id`).
    let machine_id = &meta.machine_id;
    if !crate::server::startup_tasks::runtime_machine_settled(
        &state.machine_control,
        &state.runtime_router,
        machine_id,
        false,
    ) {
        return None;
    }
    let live = state
        .runtime_router
        .runtime(machine_id)
        .is_some_and(|runtime| runtime.dispatch_epoch_is_live(parent, epoch));
    Some(!live)
}

/// Retire every `dispatch_unconfirmed` notice (all seven ledgers) that has no
/// persisted in-flight prompt and whose dispatch worker epoch is no longer
/// live, or whose recipient is soft-deleted. Returns how many rows must be
/// retried later because their Machine had not settled.
pub(crate) async fn retire_irrecoverable(state: &AppState, store: &Store) -> usize {
    retire_irrecoverable_with(store, |notice| {
        dispatch_epoch_dead(
            state,
            &notice.parent_session_id,
            notice.dispatch_worker_epoch.as_deref(),
        )
    })
    .await
}

/// [`retire_irrecoverable`] with the liveness judgement injected:
/// `Some(true)` the worker epoch is dead, `Some(false)` it is live and
/// `None` unknown (the row is retried later).
pub(super) async fn retire_irrecoverable_with(
    store: &Store,
    epoch_dead: impl Fn(&UnconfirmedNotice) -> Option<bool>,
) -> usize {
    let mut deferred = 0;
    let Ok(moved) = store.notices_tell_themselves().await else {
        return 1;
    };
    for kind in NoticeKind::ALL {
        // An actor leaves one unconfirmed for as long as nothing shows more.
        if moved && moves(kind) {
            continue;
        }
        let mut cursor: Option<(i64, String)> = None;
        loop {
            let after = cursor.as_ref().map(|(ts, id)| (*ts, id.as_str()));
            let page = match store.dispatch_unconfirmed_notices(kind, after, PAGE).await {
                Ok(page) => page,
                Err(_) => {
                    deferred += 1;
                    break;
                }
            };
            let len = page.len();
            if let Some(last) = page.last() {
                cursor = Some((last.created_at_ms, last.completion_id.clone()));
            }
            for notice in page {
                let parent = &notice.parent_session_id;
                let reason = match store.session_soft_deleted(parent).await {
                    Ok(true) => IrrecoverableReason::ParentDeleted,
                    Ok(false) => {
                        match in_flight_prompt(store, parent, &notice.effective_cmid).await {
                            Ok(true) => continue,
                            Err(_) => {
                                deferred += 1;
                                continue;
                            }
                            Ok(false) => {}
                        }
                        match epoch_dead(&notice) {
                            Some(true) => IrrecoverableReason::DispatchIrrecoverable,
                            Some(false) => continue,
                            None => {
                                deferred += 1;
                                continue;
                            }
                        }
                    }
                    Err(_) => {
                        deferred += 1;
                        continue;
                    }
                };
                if store
                    .retire_irrecoverable_dispatch_unconfirmed(
                        parent,
                        &notice.effective_cmid,
                        reason,
                        now_ms(),
                    )
                    .await
                    .is_err()
                {
                    deferred += 1;
                }
            }
            if i64::try_from(len).unwrap_or(0) < PAGE {
                break;
            }
        }
    }
    deferred
}
