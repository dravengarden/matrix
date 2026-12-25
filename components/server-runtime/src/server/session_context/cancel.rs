//! Take a continuation back while its first message still waits in its queue:
//! the message returns to the caller, the original comes back from Trash and
//! the unused destination goes there instead. See `docs/session-context.md`.
use super::*;

#[derive(Debug, Deserialize)]
pub struct CancelRequest {
    pub operation: String,
}

#[derive(Debug, Serialize)]
pub(in crate::server) struct Cancelled {
    source_session_id: String,
    text: String,
    content: Vec<serde_json::Value>,
    session: Option<crate::core::SessionMeta>,
    /// The destination stayed out of Trash; it holds no message.
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

pub(super) const CANCELLED: &str = "cancelled";

/// Shared eligibility predicate for whether `meta` (live OR in Trash!) can
/// still invoke Cancel Switch to return its sole bootstrap prompt to `source_id`.
pub(crate) fn is_cancellable_handoff_destination(
    state: &AppState,
    source_id: &str,
    meta: &crate::core::SessionMeta,
) -> bool {
    if meta.closing || meta.continued_from.as_deref() != Some(source_id) {
        return false;
    }
    let Ok(ctx) = crate::session_context::read(&state.hub, &meta.id) else {
        return false;
    };
    let accepted = ctx
        .delivery
        .as_ref()
        .is_some_and(|delivery| delivery.state == "accepted" && delivery.session_id == meta.id);
    if !accepted {
        return meta.status == crate::agent_model::Status::Starting
            && ctx
                .delivery
                .as_ref()
                .is_some_and(|d| d.state == "preparing");
    }
    let Some(cmid) = ctx.injection.as_ref().map(|inj| inj.cmid.as_str()) else {
        return false;
    };
    state
        .hub
        .handoff_queue_cancellable(&meta.id, cmid, &ctx.carried_queue_ids)
}

fn replayed(state: &AppState, returned: &crate::session_context::Returned) -> Cancelled {
    Cancelled {
        session: state
            .hub
            .session_info(&returned.source_session_id)
            .map(|info| info.meta.for_client()),
        source_session_id: returned.source_session_id.clone(),
        text: returned.text.clone(),
        content: returned.content.clone(),
        note: None,
    }
}

fn replay_cancelled(
    state: &AppState,
    target: &crate::session_context::Context,
    operation: &str,
) -> Option<Cancelled> {
    target
        .delivery
        .as_ref()
        .filter(|delivery| delivery.operation == operation && delivery.state == CANCELLED)
        .and_then(|delivery| delivery.returned.as_ref())
        .map(|returned| replayed(state, returned))
}

fn restore_source_if_trashed(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    source: &str,
) -> Result<(), String> {
    if state.hub.session_is_trashed(source) {
        super::super::session_trash::restore(state, principal, &[], &[source.to_owned()])?;
    }
    Ok(())
}

async fn finish_cancelled_draft_restore_if_needed(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    destination: &str,
    source: &str,
) -> Result<(), String> {
    use crate::core::session_continuation::PendingTransferBegin;
    if !state.hub.has_movable_drafts(destination) {
        return Ok(());
    }
    restore_source_if_trashed(state, &auth.principal, source)?;
    for attempt in 0..PENDING_TRANSFER_MAX_ATTEMPTS {
        let _locks = lock_pending_pair(&state.hub, source, destination).await;
        lineage::flush_store_barrier(state, &[source, destination]).await?;
        let plan = match state.hub.begin_restore_drafts_on_cancel_replay(
            destination,
            source,
            &auth.caller,
        ) {
            PendingTransferBegin::Prepared(plan) => *plan,
            PendingTransferBegin::NoChanges => return Ok(()),
            PendingTransferBegin::Ineligible => {
                return Err(
                    "Could not restore drafts on cancel: session is no longer eligible".into(),
                );
            }
            PendingTransferBegin::Contended => {
                drop(_locks);
                if attempt + 1 < PENDING_TRANSFER_MAX_ATTEMPTS {
                    let delay = PENDING_TRANSFER_RETRY_BASE_MS * (attempt as u64 + 1).min(8);
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    continue;
                }
                return Err(
                    "Pending draft or queue commit is still in progress; retry cancelling this switch"
                        .into(),
                );
            }
        };
        if let Some(store) = state.store.as_ref() {
            store
                .transfer_session_pending_atomic(
                    &plan.from,
                    &plan.from_durable_queue,
                    &plan.from_drafts,
                    &plan.to,
                    &plan.to_durable_queue,
                    &plan.to_drafts,
                )
                .await
                .map_err(|error| format!("Could not restore drafts on cancel ({error})"))?;
        }
        let needs_flush = state.hub.commit_transfer_pending_memory(plan);
        if needs_flush {
            lineage::flush_store_barrier(state, &[source, destination]).await?;
        }
        return Ok(());
    }
    Err("Pending draft or queue commit is still in progress; retry cancelling this switch".into())
}

async fn replay_cancelled_with_restore(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    id: &str,
    operation: &str,
    cancelled: Cancelled,
) -> Result<Cancelled, String> {
    let source = cancelled.source_session_id.clone();
    if !state.hub.has_movable_drafts(id) && !changing::is_open(state, &[&source, id]) {
        return Ok(cancelled);
    }
    let source_lock = write_lock(&source);
    let _source_guard = source_lock.lock().await;
    let lock = write_lock(id);
    let _guard = lock.lock().await;
    owned(state, &auth.principal, &source)?;
    changing::resume(state, &[&source, id]).await?;
    finish_cancelled_draft_restore_if_needed(state, auth, id, &source).await?;
    let refreshed = crate::session_context::read(&state.hub, id)?;
    Ok(replay_cancelled(state, &refreshed, operation).unwrap_or(cancelled))
}

async fn finish_cancelled_retire_and_source(
    state: &Arc<AppState>,
    id: &str,
    source: &str,
    context: &mut crate::session_context::Context,
) -> Option<String> {
    let note = if state.hub.session_is_trashed(id) {
        None
    } else {
        settlement::return_work(state, id)
            .await
            .map(|reason| format!("The new session stays open for now. {reason}"))
    };
    if note.is_none() {
        release_launching_worker(state, id);
    }
    // Best effort: the destination's receipt already records the outcome.
    if let Some(delivery) = context.delivery.as_mut() {
        delivery.state = CANCELLED.into();
        delivery.source_trashed = false;
        delivery.source_kept = None;
    }
    let saved = match advance_applied(context) {
        Ok(()) => save(state, source, context).await,
        Err(error) => Err(error),
    };
    if let Err(reason) = saved {
        tracing::warn!(session = %source, %reason, "cancelled handoff source receipt not recorded");
    }
    note
}

async fn begin_cancel_handoff_durably(
    state: &Arc<AppState>,
    destination: &str,
    source: &str,
    cmid: &str,
    carried_queue_ids: &[String],
    caller: &crate::prompt_origin::RequestCaller,
    refused: &str,
) -> Result<
    (
        crate::core::session_continuation::HandoffCancelRestorePlan,
        (
            tokio::sync::OwnedMutexGuard<()>,
            tokio::sync::OwnedMutexGuard<()>,
        ),
    ),
    String,
> {
    use crate::core::session_continuation::CancelHandoffBegin;
    for attempt in 0..PENDING_TRANSFER_MAX_ATTEMPTS {
        let pending_locks = lock_pending_pair(&state.hub, source, destination).await;
        lineage::flush_store_barrier(state, &[source, destination]).await?;
        match state.hub.begin_cancel_handoff_with_restore(
            destination,
            source,
            cmid,
            carried_queue_ids,
            caller,
        ) {
            CancelHandoffBegin::Prepared(plan) => return Ok((*plan, pending_locks)),
            CancelHandoffBegin::Refused => return Err(refused.into()),
            CancelHandoffBegin::Contended => {
                drop(pending_locks);
                if attempt + 1 < PENDING_TRANSFER_MAX_ATTEMPTS {
                    let delay = PENDING_TRANSFER_RETRY_BASE_MS * (attempt as u64 + 1).min(8);
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    continue;
                }
                return Err(
                    "Pending draft or queue commit is still in progress; retry cancelling this switch"
                        .into(),
                );
            }
        }
    }
    Err("Pending draft or queue commit is still in progress; retry cancelling this switch".into())
}

pub(in crate::server) async fn take_back(
    state: Arc<AppState>,
    auth: AuthenticatedProductRequest,
    id: String,
    request: CancelRequest,
) -> Result<Cancelled, String> {
    current_authority(&state, &auth)?;
    let destination = owned(&state, &auth.principal, &id)?.meta;
    let initial_context = crate::session_context::read(&state.hub, &id)?;
    // A lost reply is replayed from the destination's receipt, which keeps
    // the message once it left the queue. If drafts somehow remained on the
    // destination (e.g. a legacy pre-atomic cancel), finish restoring them
    // under the write locks before returning.
    if let Some(cancelled) = replay_cancelled(&state, &initial_context, &request.operation) {
        return replay_cancelled_with_restore(&state, &auth, &id, &request.operation, cancelled)
            .await;
    }
    let source = destination
        .continued_from
        .ok_or("This session did not continue another one")?;
    // Same order as a send: source first, then its destination.
    let source_lock = write_lock(&source);
    let _source_guard = source_lock.lock().await;
    let lock = write_lock(&id);
    let _guard = lock.lock().await;
    owned(&state, &auth.principal, &source)?;
    changing::resume(&state, &[&source, &id]).await?;
    let mut target = crate::session_context::read(&state.hub, &id)?;
    if let Some(cancelled) = replay_cancelled(&state, &target, &request.operation) {
        finish_cancelled_draft_restore_if_needed(&state, &auth, &id, &cancelled.source_session_id)
            .await?;
        return Ok(cancelled);
    }
    let cmid = target
        .delivery
        .as_ref()
        .filter(|delivery| {
            delivery.operation == request.operation
                && delivery.session_id == id
                && delivery.state == "accepted"
        })
        .and(target.injection.as_ref())
        .map(|injection| injection.cmid.clone())
        .ok_or("This handoff can no longer be taken back")?;
    let mut context = crate::session_context::read(&state.hub, &source)?;
    if !context
        .delivery
        .as_ref()
        .is_some_and(|delivery| delivery.operation == request.operation)
    {
        return Err("The original session has moved on since this handoff".into());
    }
    let refused = "The new agent already has this message; stop it instead, or remove other queued messages first";
    if !state
        .hub
        .handoff_queue_cancellable(&id, &cmid, &target.carried_queue_ids)
    {
        return Err(refused.into());
    }
    let with_actor = [&id, &source].map(|session| state.hub.is_actor_session(session));
    if with_actor == [true, true] {
        restore_source_if_trashed(&state, &auth.principal, &source)?;
        // Otherwise a crash could leave what comes back in a session in the Trash.
        lineage::flush_store_barrier(&state, &[&source]).await?;
        let names = (id.as_str(), source.as_str(), request.operation.as_str());
        let words = changing::take_back(&state, &auth.caller, names, &cmid, &target);
        let words = Box::pin(words).await?;
        let note = finish_cancelled_retire_and_source(&state, &id, &source, &mut context).await;
        return Ok(answer(&state, source, words, note));
    }
    // Otherwise the way back is one transaction of the main Store. A session that an
    // actor has comes back to the Hub first, with all its messages.
    for (session, with_actor) in [&id, &source].into_iter().zip(with_actor) {
        if with_actor {
            changing::bring_back(&state, session).await?;
        }
    }
    restore_source_if_trashed(&state, &auth.principal, &source)?;
    let (plan, _pending_locks) = begin_cancel_handoff_durably(
        &state,
        &id,
        &source,
        &cmid,
        &target.carried_queue_ids,
        &auth.caller,
        refused,
    )
    .await?;
    let (text, content) = (plan.taken.text.clone(), plan.taken.content.clone());
    if let Some(delivery) = target.delivery.as_mut() {
        delivery.state = CANCELLED.into();
        delivery.returned = Some(crate::session_context::Returned {
            source_session_id: source.clone(),
            text: text.clone(),
            content: content.clone(),
        });
    }
    target.injection = None;
    target.carried_queue_ids.clear();
    advance_applied(&mut target)?;
    let target_key = crate::session_context::key(&id);
    let target_value = serde_json::to_value(&target).expect("session context serializes");
    if let Some(store) = state.store.as_ref() {
        let committed = store
            .commit_handoff_cancellation_with_restore(
                &id,
                &plan.expected_dest_queue,
                &plan.expected_dest_drafts,
                &plan.dest_next_drafts,
                &source,
                &plan.source_durable_next_queue,
                &plan.source_next_drafts,
                &target_key,
                &target_value,
            )
            .await
            .map_err(|error| format!("Could not cancel switch ({error})"))?;
        if !committed {
            return Err(refused.into());
        }
    }
    let needs_flush =
        state
            .hub
            .commit_cancel_handoff_memory_with_restore(plan, target_key, target_value);
    if needs_flush {
        lineage::flush_store_barrier(&state, &[&source, &id]).await?;
    }
    drop(_pending_locks);
    let note = finish_cancelled_retire_and_source(&state, &id, &source, &mut context).await;
    Ok(answer(&state, source, (text, content), note))
}

fn answer(
    state: &AppState,
    source: String,
    (text, content): (String, Vec<serde_json::Value>),
    note: Option<String>,
) -> Cancelled {
    let info = state.hub.session_info(&source);
    Cancelled {
        session: info.map(|info| info.meta.for_client()),
        source_session_id: source,
        text,
        content,
        note,
    }
}

/// Trash hibernates an idle worker, but this one may still be launching for
/// the message just taken back. Release it once it is up; nothing can prompt
/// a trashed session meanwhile.
pub(super) fn release_launching_worker(state: &Arc<AppState>, id: &str) {
    const POLL: std::time::Duration = std::time::Duration::from_secs(2);
    const ATTEMPTS: usize = 90;
    let state = Arc::downgrade(state);
    let id = id.to_owned();
    tokio::spawn(async move {
        for _ in 0..ATTEMPTS {
            tokio::time::sleep(POLL).await;
            let Some(state) = state.upgrade() else { return };
            let Some(status) = state.hub.status(&id) else {
                return;
            };
            if !state.hub.session_is_trashed(&id)
                || matches!(
                    status,
                    crate::agent_model::Status::Exited
                        | crate::agent_model::Status::Crashed
                        | crate::agent_model::Status::Interrupted
                )
            {
                return;
            }
            if status == crate::agent_model::Status::Running
                && state.supervisor.has_live_worker(&id)
            {
                if let Err(reason) = state.supervisor.hibernate_session(&id) {
                    tracing::info!(session = %id, %reason, "cancelled continuation kept its worker");
                }
                return;
            }
        }
    });
}

pub async fn cancel(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(request): Json<CancelRequest>,
) -> Response {
    match tokio::spawn(take_back(state, auth, id, request)).await {
        Ok(Ok(cancelled)) => (StatusCode::OK, Json(cancelled)).into_response(),
        Ok(Err(error)) => failure(error),
        Err(_) => failure("Cancel outcome is unknown; check both sessions before retrying".into()),
    }
}
