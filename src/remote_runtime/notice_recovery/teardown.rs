//! Teardown/rejection notice requeue retries and atomic cold-revive + prompt
//! admission for [`super::super::RemoteRuntime`].

use super::{
    Arc, CoreCommand, NoticeRequeueRequest, Ordering, Shared, StartSession, Status,
    UndeliveredRequeue, WorkerSnapshot, WorkerState, canonical_notice_payload,
    is_runtime_ledger_notice_cmid,
};
use crate::core::{ActorPromptEnd, Of};

/// Only the notices of these Providers go back into the queue by themselves after their
/// worker was replaced. Any other Provider, also one that is not known here, may have an
/// account that nothing is sent to again without a person.
pub(super) const RETRIED_PROVIDERS: [&str; 6] = [
    "codex",
    "codex-deepseek",
    "deepseek-harness",
    "grok",
    "matrix-pi-deepseek",
    "matrix-pi-openai",
];

struct UnsentDisconnectNotice {
    session_id: String,
    command_id: String,
    text: String,
    content: Vec<serde_json::Value>,
    cid: String,
    was_optimistic_revival: bool,
}

fn extract_unsent_notices_on_disconnect(shared: &Shared) -> Vec<UnsentDisconnectNotice> {
    let raw = {
        let mut pending = shared.pending.lock();
        let attempted = shared.attempted_sends.lock();
        let mut sent = shared.sent.lock();
        let mut fenced = shared.fenced_commands.lock();
        let keys: Vec<String> = pending
            .iter()
            .filter_map(|(key, cmd)| {
                if attempted.contains(key) {
                    return None;
                }
                match cmd {
                    CoreCommand::Prompt {
                        cmid: Some(cid), ..
                    } if is_runtime_ledger_notice_cmid(cid) => Some(key.clone()),
                    _ => None,
                }
            })
            .collect();
        let mut extracted = Vec::with_capacity(keys.len());
        for key in keys {
            sent.remove(&key);
            fenced.remove(&key);
            if let Some(CoreCommand::Prompt {
                session_id,
                command_id,
                content,
                cmid: Some(cid),
                ..
            }) = pending.remove(&key)
            {
                let text = content
                    .iter()
                    .filter_map(|v| v.get("text").and_then(serde_json::Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n");
                extracted.push((session_id, command_id, text, content, cid));
            }
        }
        extracted
    };
    raw.into_iter()
        .map(|(session_id, command_id, text, content, cid)| {
            let has_live_worker = shared
                .workers
                .lock()
                .get(&session_id)
                .is_some_and(crate::runtime_wire::WorkerSnapshot::has_connected_owner);
            let was_optimistic_revival =
                !has_live_worker && shared.optimistic_revivals.lock().remove(&session_id);
            UnsentDisconnectNotice {
                session_id,
                command_id,
                text,
                content,
                cid,
                was_optimistic_revival,
            }
        })
        .collect()
}

/// Retry conditional FIFO requeue while the store writer is alive; if all
/// attempts exhaust under contention/error, attempt a direct durable claim
/// stamp clear before falling back to in-memory retention so shutdown never
/// leaves a provably unsent notice stamped as `dispatch_unconfirmed` (Round 3 #9).
async fn commit_or_retry_teardown_requeue(
    hub: &crate::core::Hub,
    store: Option<&crate::store::Store>,
    req: &NoticeRequeueRequest,
) -> bool {
    let mut last_writer_closed = false;
    for (attempt, delay_ms) in [0_u64, 25, 50, 100].into_iter().enumerate() {
        if attempt > 0 {
            if !hub.has_store_writer() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        }
        match hub.preview_and_send_undelivered_notice_requeue(req.clone()) {
            UndeliveredRequeue::NoStore => return true,
            UndeliveredRequeue::Pending(mut preview, rx) => match rx.await {
                Ok(Ok(true)) => {
                    hub.commit_undelivered_notice_requeue(&mut preview);
                    return true;
                }
                Ok(Ok(false)) => {
                    hub.abort_undelivered_notice_requeue(&mut preview, false);
                    return false;
                }
                Ok(Err(_)) => {
                    hub.abort_undelivered_notice_requeue(&mut preview, false);
                }
                Err(_) => {
                    last_writer_closed = true;
                    hub.fallback_undelivered_notice_requeue(&mut preview);
                    break;
                }
            },
            UndeliveredRequeue::Rejected(_) => {}
        }
    }
    if let Some(store) = store {
        let now = chrono::Utc::now().timestamp_millis();
        let _ = store
            .clear_call_notice_dispatching(
                &req.session_id,
                &req.cmid,
                None,
                req.expected_command_id.as_deref(),
                now,
            )
            .await;
    }
    if !last_writer_closed {
        hub.fallback_undelivered_notice_requeue_rejected(req);
    }
    true
}

fn undo_revival(shared: &Shared, session: &str, was_optimistic: bool) {
    if was_optimistic && shared.hub.status(session) == Some(Status::Starting) {
        shared.hub.set_status(session, Status::Exited, None);
    }
}

/// On runtime teardown (`disconnect`), durably requeue and release any
/// `call-notice:` prompts that were queued in `RemoteRuntime` but PROVABLY
/// NEVER handed off to `native_admission::send`.
pub(in crate::remote_runtime) fn requeue_unsent_notices_on_disconnect(shared: &Arc<Shared>) {
    let mut unsent = extract_unsent_notices_on_disconnect(shared);
    unsent.retain(|item| {
        let (session, command) = (item.session_id.as_str(), item.command_id.as_str());
        // It goes again when the Machine is back, as the Hub's.
        let end = never_left(crate::core::MACHINE_CONNECTION_WAIT, true);
        let of_actor = ends_for_actor(shared, session, command, end);
        if of_actor {
            super::super::prompt_tracking::retire_command(shared, session, command);
            undo_revival(shared, session, item.was_optimistic_revival);
        }
        !of_actor
    });
    if unsent.is_empty() {
        return;
    }
    let wake_cb = shared.teardown_notice_wake.lock().clone();
    let store = shared
        .native_store
        .lock()
        .as_ref()
        .map(|(_, store)| store.clone());
    if tokio::runtime::Handle::try_current().is_ok() {
        let hub = shared.hub.clone();
        shared.hub.spawn_teardown_requeue(async move {
            for item in unsent {
                let _commit_guard = hub.pending_commit_lock(&item.session_id).await;
                let (text, content) = if let Some(store) = store.as_ref()
                    && let Ok(Some(rebuilt)) =
                        canonical_notice_payload(store, &item.session_id, &item.cid).await
                {
                    rebuilt
                } else {
                    (item.text, item.content)
                };
                let req = NoticeRequeueRequest {
                    session_id: item.session_id.clone(),
                    text,
                    content,
                    cmid: item.cid.clone(),
                    expected_command_id: Some(item.command_id.clone()),
                    expected_worker_epoch: None,
                    require_worker_epoch_match: false,
                    receipt_key: format!("teardown:{}", item.command_id),
                    require_claim_release: true,
                };
                let retained = commit_or_retry_teardown_requeue(&hub, store.as_ref(), &req).await;
                if retained {
                    if item.was_optimistic_revival
                        && hub.status(&item.session_id) == Some(Status::Starting)
                    {
                        hub.set_status(&item.session_id, Status::Exited, None);
                    }
                    if let Some(wake) = wake_cb.as_ref() {
                        wake(&item.session_id, &item.cid);
                    }
                }
            }
        });
    } else {
        for item in unsent {
            let req = NoticeRequeueRequest {
                session_id: item.session_id.clone(),
                text: item.text,
                content: item.content,
                cmid: item.cid.clone(),
                expected_command_id: Some(item.command_id.clone()),
                expected_worker_epoch: None,
                require_worker_epoch_match: false,
                receipt_key: format!("teardown:{}", item.command_id),
                require_claim_release: true,
            };
            if shared.hub.has_store_writer() {
                shared
                    .hub
                    .fallback_undelivered_notice_requeue_rejected(&req);
            } else {
                let _ = shared.hub.preview_and_send_undelivered_notice_requeue(req);
            }
            undo_revival(shared, &item.session_id, item.was_optimistic_revival);
            if let Some(wake) = wake_cb.as_ref() {
                wake(&item.session_id, &item.cid);
            }
        }
    }
}

/// The actor of a session took its notice itself, so the Hub has no claim to release and
/// no queue for it. The actor hears how the send under this very command ended. A report
/// that comes twice or late finds none, and changes nothing. False: the notice is the Hub's.
fn ends_for_actor(shared: &Shared, session: &str, command: &str, end: ActorPromptEnd) -> bool {
    let hub = &shared.hub;
    hub.end_actor_prompt(session, Of::Command(command), end) || hub.is_actor_session(session)
}

/// As for its other prompts: `passes` when it may go again by itself.
fn never_left(reason: &str, passes: bool) -> ActorPromptEnd {
    ActorPromptEnd::Returned {
        reason: reason.to_owned(),
        keeps_request: false,
        passes,
    }
}

/// The recovery that this notice waited for was given up. True: its actor knows.
pub(super) fn aborted_for_actor(
    shared: &Shared,
    session: &str,
    command: &str,
    written: bool,
    reason: &str,
) -> bool {
    let end = if written {
        let reason = reason.to_owned();
        ActorPromptEnd::Unconfirmed { reason }
    } else {
        never_left(reason, false)
    };
    ends_for_actor(shared, session, command, end)
}

fn requeue_rejected_without_cid(
    shared: &Shared,
    session_id: &str,
    command: Option<CoreCommand>,
    reason: Option<String>,
) {
    let provenance = match &command {
        Some(CoreCommand::Prompt { command_id, .. }) => Some(
            super::super::prompt_tracking::provenance_for_controller_command(
                shared, session_id, command_id, None,
            ),
        ),
        _ => None,
    };
    super::super::handle_rejected_command_with_provenance(
        &shared.hub,
        session_id,
        command,
        reason,
        provenance,
    );
}

fn requeue_rejected_ordinary_prompt(
    shared: &Shared,
    session_id: &str,
    command_id: String,
    content: Vec<serde_json::Value>,
    cid: String,
    reason: Option<String>,
) {
    let provenance = super::super::prompt_tracking::provenance_for_controller_command(
        shared,
        session_id,
        &command_id,
        Some(&cid),
    );
    super::super::handle_rejected_command_with_provenance(
        &shared.hub,
        session_id,
        Some(CoreCommand::Prompt {
            session_id: session_id.to_owned(),
            command_id,
            turn_id: String::new(),
            content,
            cmid: Some(cid),
            trace: None,
            echo_artifacts: false,
            observe_subagents: false,
            expected_worker_epoch: None,
            acknowledged_uncertain_sequence: None,
        }),
        reason,
        Some(provenance),
    );
}

/// Route a rejected `CoreCommand` back to `Hub`: ordinary prompts use
/// `handle_rejected_command`, while `call-notice:` prompts use conditional
/// durable requeue under `pending_commit_lock` so a late rejection can never
/// reinsert an already-consumed or settled completion notice, and releases
/// the exact dispatch guard when SQL confirms settlement (Round 3 #14).
pub(in crate::remote_runtime) fn requeue_rejected_command(
    shared: &Shared,
    session_id: &str,
    command: Option<CoreCommand>,
    reason: Option<String>,
) {
    let Some(CoreCommand::Prompt {
        command_id,
        content,
        cmid: Some(cid),
        ..
    }) = command
    else {
        requeue_rejected_without_cid(shared, session_id, command, reason);
        return;
    };
    if !is_runtime_ledger_notice_cmid(&cid) {
        requeue_rejected_ordinary_prompt(shared, session_id, command_id, content, cid, reason);
        return;
    }
    super::super::prompt_tracking::retire_command(shared, session_id, &command_id);
    let reason = reason.unwrap_or_else(|| "runtime rejected command".to_owned());
    if ends_for_actor(shared, session_id, &command_id, never_left(&reason, false)) {
        (shared.hub).broadcast_error(Some(session_id.to_owned()), reason);
        return;
    }
    let fallback_text = content
        .iter()
        .filter_map(|value| value.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    shared
        .hub
        .broadcast_error(Some(session_id.to_owned()), reason);
    shared.hub.note_notice_refused(session_id, &cid);
    let store = shared
        .native_store
        .lock()
        .as_ref()
        .map(|(_, store)| store.clone());
    if tokio::runtime::Handle::try_current().is_ok() {
        let hub = shared.hub.clone();
        let session_id = session_id.to_owned();
        shared.hub.spawn_teardown_requeue(async move {
            let _commit_guard = hub.pending_commit_lock(&session_id).await;
            let (text, content) = if let Some(store) = store.as_ref()
                && let Ok(Some(rebuilt)) = canonical_notice_payload(store, &session_id, &cid).await
            {
                rebuilt
            } else {
                (fallback_text, content)
            };
            let req = NoticeRequeueRequest {
                session_id: session_id.clone(),
                text,
                content,
                cmid: cid,
                expected_command_id: Some(command_id.clone()),
                expected_worker_epoch: None,
                require_worker_epoch_match: false,
                receipt_key: format!("rejected:{command_id}"),
                require_claim_release: true,
            };
            match hub.preview_and_send_undelivered_notice_requeue(req.clone()) {
                UndeliveredRequeue::NoStore => {}
                UndeliveredRequeue::Pending(mut preview, rx) => match rx.await {
                    Ok(Ok(true)) => hub.commit_undelivered_notice_requeue(&mut preview),
                    Ok(Ok(false)) => {
                        // Round 3 #14: SQL confirmed this notice is already
                        // settled (e.g. consumed by `calls.result`); do not
                        // reinsert it, but release the exact rejected dispatch
                        // guard so the parent queue is not blocked forever.
                        hub.release_rejected_settled_notice_dispatch(&mut preview);
                    }
                    Ok(Err(_)) | Err(_) => hub.fallback_undelivered_notice_requeue(&mut preview),
                },
                UndeliveredRequeue::Rejected(_) => {
                    hub.fallback_undelivered_notice_requeue_rejected(&req);
                }
            }
        });
    } else {
        let req = NoticeRequeueRequest {
            session_id: session_id.to_owned(),
            text: fallback_text,
            content,
            cmid: cid,
            expected_command_id: Some(command_id.clone()),
            expected_worker_epoch: None,
            require_worker_epoch_match: false,
            receipt_key: format!("rejected:{command_id}"),
            require_claim_release: true,
        };
        if shared.hub.has_store_writer() {
            shared
                .hub
                .fallback_undelivered_notice_requeue_rejected(&req);
        } else {
            let _ = shared.hub.preview_and_send_undelivered_notice_requeue(req);
        }
    }
}

/// Atomically revive a dormant session and enqueue its triggering prompt under
/// `projection_fence` so `disconnect()` cannot interleave between projecting
/// `Status::Starting` and inserting the prompt into `pending` (Round 3 #10).
/// Lock order: `projection_fence` -> `config_startups` -> `recovery_fences` ->
/// `pending` -> `sent`.
#[allow(clippy::too_many_arguments)]
pub(in crate::remote_runtime) fn revive_and_try_prompt(
    shared: &Arc<Shared>,
    mut session: StartSession,
    command_id: String,
    turn_id: String,
    content: Vec<serde_json::Value>,
    cmid: Option<String>,
    trace: Option<crate::runtime_trace::TraceCarrier>,
) -> std::result::Result<String, String> {
    session.adopt_only = false;
    if session.generation.is_empty() {
        session.generation.clone_from(&shared.desired_generation);
    }
    let session_id = session.session_id.clone();
    let echo_artifacts = shared.hub.store_prompt_images(&content);
    let tracked = super::super::prompt_tracking::prepare_sent_prompt(
        &shared.hub,
        &session_id,
        &turn_id,
        cmid.as_deref(),
        &content,
    );
    // Check fences before admitting the durable in-flight write, then admit
    // BEFORE queueing `CoreCommand::Prompt` so `send_pending` never transmits
    // before the recovery record commits (R5-H2).
    if *shared.projection_fence.lock() || shared.shutdown.load(Ordering::Acquire) {
        return Err("Machine runtime disconnected before prompt handoff".to_owned());
    }
    if shared
        .recovery_fences
        .lock()
        .get(&session_id)
        .is_some_and(|f| f.state == super::RecoveryFenceState::Failed)
    {
        return Err(
            "Execution recovery failed; prompt retained until recovery succeeds".to_owned(),
        );
    }
    super::super::prompt_tracking::admit_and_track_prompt(
        shared,
        &session_id,
        &command_id,
        tracked,
    )?;
    {
        let fenced = shared.projection_fence.lock();
        if *fenced || shared.shutdown.load(Ordering::Acquire) {
            super::super::prompt_tracking::retire_command(shared, &session_id, &command_id);
            return Err("Machine runtime disconnected before prompt handoff".to_owned());
        }
        let has_worker = shared.workers.lock().contains_key(&session_id);
        let mut startups = shared.config_startups.lock();
        let recovery_fences = shared.recovery_fences.lock();
        if recovery_fences
            .get(&session_id)
            .is_some_and(|f| f.state == super::RecoveryFenceState::Failed)
        {
            super::super::prompt_tracking::retire_command(shared, &session_id, &command_id);
            return Err(
                "Execution recovery failed; prompt retained until recovery succeeds".to_owned(),
            );
        }
        let mut pending = shared.pending.lock();
        let mut sent = shared.sent.lock();
        if !has_worker {
            startups.insert(session_id.clone());
            shared.config_sync_epochs.lock().remove(&session_id);
        }
        shared.optimistic_revivals.lock().insert(session_id.clone());
        if !shared.resetting.lock().contains(&session_id) {
            let ensure_key = format!("ensure:{session_id}");
            sent.remove(&ensure_key);
            pending.insert(ensure_key, CoreCommand::EnsureSession { session });
        }
        sent.remove(&command_id);
        pending.insert(
            command_id.clone(),
            CoreCommand::Prompt {
                session_id: session_id.clone(),
                command_id: command_id.clone(),
                turn_id,
                content,
                cmid,
                trace,
                echo_artifacts,
                observe_subagents: true,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        drop(sent);
        drop(pending);
        drop(recovery_fences);
        drop(startups);
        shared.hub.set_status(&session_id, Status::Starting, None);
    }
    super::super::prompt_tracking::start_prompt_commit_waiter(shared, &command_id);
    super::super::queue_persisted_config_for_session(shared, &session_id, false);
    let _ = shared.notify.send(());
    Ok(command_id)
}

/// Classify whether a negative `CommandAck` for `command` represents an
/// ambiguous prompt delivery (must park as draft rather than auto-requeue).
/// `written_before`: this is not the answer to its first and only write on this
/// connection. The Machine may have begun anew since, so whatever it says is only
/// about the last write.
pub(in crate::remote_runtime) fn is_ambiguous_prompt_rejection(
    command: Option<&CoreCommand>,
    written_before: bool,
    reason: Option<&str>,
) -> bool {
    if !matches!(command, Some(CoreCommand::Prompt { .. })) {
        return false;
    }
    let explicit_ambiguous = reason.is_some_and(|message| {
        message.starts_with("delivery_ambiguous:")
            || message.starts_with("worker epoch changed before prompt admission")
    });
    explicit_ambiguous || written_before
}

/// True ONLY when a connected, non-terminal replacement worker epoch has
/// superseded the prompt's bound `expected_worker_epoch`.
pub(in crate::remote_runtime) fn replacement_worker_superseded_epoch(
    shared: &Shared,
    session_id: &str,
    command: &CoreCommand,
) -> Option<WorkerSnapshot> {
    let CoreCommand::Prompt {
        expected_worker_epoch: Some(bound),
        ..
    } = command
    else {
        return None;
    };
    shared
        .workers
        .lock()
        .get(session_id)
        .filter(|worker| {
            worker.worker_epoch != *bound
                && worker.has_connected_owner()
                && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
        })
        .cloned()
}

pub(super) fn strip_prompt_preamble_and_text(
    hub: &crate::core::Hub,
    session_id: &str,
    cmid: Option<&str>,
    content: Vec<serde_json::Value>,
) -> (String, Vec<serde_json::Value>) {
    let cleaned = crate::session_context::without_preamble(hub, session_id, cmid, content);
    let text = cleaned
        .iter()
        .filter_map(|part| part.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    (text, cleaned)
}

/// Park an already-attempted prompt whose delivery across a worker change is
/// ambiguous using Hub's `park_recovery_draft` contract, stripping generated
/// context preamble first (Finding 8).
pub(in crate::remote_runtime) fn park_ambiguous_prompt_command(
    shared: &Shared,
    session_id: &str,
    command: CoreCommand,
    reason: &str,
) {
    if let CoreCommand::Prompt {
        command_id,
        content,
        cmid,
        ..
    } = command
    {
        let notice = cmid.as_deref().is_some_and(is_runtime_ledger_notice_cmid);
        if notice {
            super::super::prompt_tracking::retire_command(shared, session_id, &command_id);
        } else {
            // Its record is the only stored copy of the text until the draft is stored.
            let tracked = &shared.in_flight_prompts;
            tracked.lock().retire_command(&command_id);
        }
        let end = || ActorPromptEnd::Unconfirmed {
            reason: reason.to_owned(),
        };
        // An actor can send in a session that is not its own yet, so it is asked first.
        let of_actor = notice && ends_for_actor(shared, session_id, &command_id, end());
        if notice
            && !of_actor
            && let Some(cmid) = cmid.as_ref()
            && shared.hub.has_store_writer()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            let (text, cleaned) =
                strip_prompt_preamble_and_text(&shared.hub, session_id, Some(cmid), content);
            let notice = (command_id, text, cleaned, cmid.clone());
            park_notice(shared, session_id.to_owned(), notice, reason.to_owned());
            return;
        }
        super::super::prompt_tracking::retire_command(shared, session_id, &command_id);
        if !of_actor {
            let (text, cleaned) =
                strip_prompt_preamble_and_text(&shared.hub, session_id, cmid.as_deref(), content);
            let hub = &shared.hub;
            if !hub.park_dispatched_draft(session_id, text, cleaned, cmid, Some(&command_id)) {
                return;
            }
        }
        shared
            .hub
            .broadcast_error(Some(session_id.to_owned()), reason.to_owned());
    }
}

/// The first tries, which a stop of the Controller waits for.
const PARK_TRIES: [u64; 6] = [0, 25, 50, 100, 250, 500];
const PARK_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);

/// Keep a notice as a draft. Its stored record goes only after the draft is stored, so a
/// start can still find what this process did not finish.
pub(super) fn park_notice(
    shared: &Shared,
    session: String,
    notice: (String, String, Vec<serde_json::Value>, String),
    reason: String,
) {
    let command = notice.0.clone();
    (shared.in_flight_prompts.lock()).retire_command(&command);
    let hub = shared.hub.clone();
    shared.hub.spawn_teardown_requeue(async move {
        // The session may have moved to an actor, which finds the stored record.
        let ours = || hub.work_owner(&session) == crate::core::WorkOwner::Hub;
        for delay in PARK_TRIES {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            if let Some(made) = hub.park_notice_durably(&session, &notice, ours).await {
                finish_parked_notice(&hub, &session, command, made.then_some(reason));
                return;
            }
        }
        tracing::error!(session, "a notice cannot be stored as a draft yet");
        tokio::spawn(async move {
            let ours = || hub.work_owner(&session) == crate::core::WorkOwner::Hub;
            while hub.has_store_writer()
                && hub.session_info(&session).is_some()
                && !hub.is_actor_session(&session)
            {
                tokio::time::sleep(PARK_AGAIN).await;
                if let Some(made) = hub.park_notice_durably(&session, &notice, ours).await {
                    finish_parked_notice(&hub, &session, command, made.then_some(reason));
                    return;
                }
            }
        });
    });
}

/// The draft of a notice is stored, or the notice needs none: its record can go.
pub(super) fn finish_parked_notice(
    hub: &crate::core::Hub,
    session: &str,
    command_id: String,
    draft: Option<String>,
) {
    hub.has_told(session, &command_id);
    let retired = crate::store::InFlightPromptMutation::RetireCommand { command_id };
    hub.mutate_in_flight_prompts(session, retired);
    if let Some(reason) = draft {
        hub.broadcast_error(Some(session.to_owned()), reason);
    }
}

/// Park and retire a pending cross-epoch or disconnected prompt synchronously
/// via `Hub::park_recovery_draft`, then reconcile the idle guard against the
/// current admitted worker when a replacement epoch superseded the prompt.
pub(in crate::remote_runtime) fn park_and_retire_ambiguous_pending(
    shared: &Shared,
    session_id: &str,
    key: &str,
    version: u64,
    command: CoreCommand,
    reason: &str,
    replacement_worker: Option<&WorkerSnapshot>,
) {
    let removed = {
        let mut pending = shared.pending.lock();
        let removed = pending.remove_if_version(key, version);
        if removed.is_some() {
            shared.sent.lock().remove(key);
            shared.attempted_sends.lock().remove(key);
            shared.retransmitted_sends.lock().remove(key);
            shared.fenced_commands.lock().remove(key);
        }
        removed
    };
    if removed.is_none() {
        return;
    }
    park_ambiguous_prompt_command(shared, session_id, command, reason);
    if replacement_worker.is_some() {
        let current = shared.workers.lock().get(session_id).cloned();
        if let Some(current) = current {
            reconcile_idle_guard_for_snapshot(shared, session_id, &current);
        }
    }
}

/// An accepted reset proves that an attempted, unbound send can no longer
/// be deduplicated against the worker it may have reached. Unlike a normal
/// snapshot, this is an explicit replacement boundary even without an epoch
/// on the original command. Preserve ordinary prompts as drafts; tracked
/// notices retain their existing ledger recovery rather than replaying.
pub(in crate::remote_runtime) fn retire_unbound_prompts_after_reset(
    shared: &Shared,
    session_id: &str,
) {
    let entries: Vec<_> = {
        let pending = shared.pending.lock();
        let attempted = shared.attempted_sends.lock();
        let fenced = shared.fenced_commands.lock();
        pending
            .iter_with_versions()
            .filter_map(|(key, version, command)| match command {
                CoreCommand::Prompt {
                    session_id: owner,
                    expected_worker_epoch: None,
                    ..
                } if owner == session_id && attempted.contains(key) && !fenced.contains(key) => {
                    Some((key.clone(), version, command.clone()))
                }
                _ => None,
            })
            .collect()
    };
    for (key, version, command) in entries {
        park_and_retire_ambiguous_pending(
            shared,
            session_id,
            &key,
            version,
            command,
            "prompt delivery before worker reset is unresolved; retained as draft",
            None,
        );
    }
}

/// How long the Machine may take to say what became of a notice whose worker was
/// replaced. The session is occupied meanwhile.
const ANSWER_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

fn is_notice(command: &CoreCommand) -> bool {
    matches!(command, CoreCommand::Prompt { cmid: Some(cmid), .. }
        if is_runtime_ledger_notice_cmid(cmid))
}

/// Whether another worker was reported after the one this prompt was written for,
/// also when that one has ended since.
pub(super) fn bound_to_former_worker(
    shared: &Shared,
    session: &str,
    command: &CoreCommand,
) -> bool {
    let CoreCommand::Prompt {
        command_id,
        expected_worker_epoch: Some(bound),
        ..
    } = command
    else {
        return false;
    };
    if shared.pending.lock().was_superseded(command_id) {
        return true;
    }
    let workers = shared.workers.lock();
    (workers.get(session)).is_some_and(|worker| is_another_worker(worker, bound))
}

fn runs(worker: &WorkerSnapshot) -> bool {
    worker.has_connected_owner()
        && !matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
}

/// Whether a person decides about a notice of a former worker although no worker had it:
/// the session is not known to be of one of [`RETRIED_PROVIDERS`].
pub(super) fn refused_for_a_person(shared: &Shared, session: &str) -> bool {
    (shared.hub.session_info(session))
        .is_none_or(|info| !RETRIED_PROVIDERS.contains(&info.meta.provider.as_str()))
}

/// The Machine names what is not a worker by an epoch of its own.
fn is_another_worker(worker: &WorkerSnapshot, bound: &str) -> bool {
    worker.worker_epoch != bound && (runs(worker) || !worker.worker_epoch.starts_with("broker-"))
}

/// Remember the notices that were written for a worker before this one: it may be gone
/// again when the Machine answers.
fn note_superseded_notices(shared: &Shared, worker: &WorkerSnapshot) {
    let mut pending = shared.pending.lock();
    let attempted = shared.attempted_sends.lock();
    pending.note_superseded(|key, command| {
        matches!(command, CoreCommand::Prompt {
            session_id,
            expected_worker_epoch: Some(bound),
            ..
        } if *session_id == worker.session_id
            && attempted.contains(key)
            && is_notice(command)
            && is_another_worker(worker, bound))
    });
}

/// What became of the prompt of this command is stored: nothing waits for it any more, and
/// a later refusal says nothing new about it.
pub(in crate::remote_runtime) fn retire_settled_prompt(
    shared: &Shared,
    session: &str,
    cmid: &str,
    key: &str,
) {
    let mut pending = shared.pending.lock();
    let same = matches!(pending.get(key), Some(CoreCommand::Prompt { session_id, cmid: Some(id), .. })
        if session_id == session && id == cmid);
    if same {
        pending.remove(key);
        drop(pending);
        super::clear_acked_command(shared, key);
    }
}

/// Whether the Machine still has to answer this notice. It reports a new worker
/// before it refuses a prompt that was written for the last one, so the report alone
/// does not say that the notice is lost. After a second send, or on another
/// connection, no answer would settle the first one.
fn answer_is_due(shared: &Shared, key: &str, command: &CoreCommand) -> bool {
    is_notice(command)
        && shared.sent.lock().contains(key)
        && !shared.retransmitted_sends.lock().contains(key)
}

/// Without an answer in time the notice may have arrived: only a person sends it again.
fn end_unanswered_notice(shared: &Arc<Shared>, session: &str, key: String, version: u64) {
    let (shared, session) = (Arc::downgrade(shared), session.to_owned());
    tokio::spawn(async move {
        tokio::time::sleep(ANSWER_LIMIT).await;
        let Some(shared) = shared.upgrade() else {
            return;
        };
        let waiting = {
            let pending = shared.pending.lock();
            let same = pending.version(&key) == Some(version);
            same.then(|| pending.get(&key).cloned()).flatten()
        };
        let Some(command) = waiting else {
            return;
        };
        let worker = shared.workers.lock().get(&session).cloned();
        let reason = "the Machine did not say whether this notice arrived; retained as draft";
        park_and_retire_ambiguous_pending(
            &shared,
            &session,
            &key,
            version,
            command,
            reason,
            worker.as_ref(),
        );
    });
}

/// Park and retire any still-pending (including already-`sent`) prompt whose
/// bound `expected_worker_epoch` was superseded by a live replacement worker
/// snapshot while the Machine tunnel stayed connected. A notice that the Machine
/// still has to answer waits for that, for a limited time.
pub(in crate::remote_runtime) fn retire_superseded_prompts_for_snapshot(
    shared: &Arc<Shared>,
    worker: &WorkerSnapshot,
) {
    note_superseded_notices(shared, worker);
    if !runs(worker) {
        return;
    }
    let superseded: Vec<(String, u64, CoreCommand)> = {
        let pending = shared.pending.lock();
        let attempted = shared.attempted_sends.lock();
        let fenced = shared.fenced_commands.lock();
        pending
            .iter_with_versions()
            .filter_map(|(key, version, cmd)| {
                if !attempted.contains(key) || fenced.contains(key) {
                    return None;
                }
                match cmd {
                    CoreCommand::Prompt {
                        session_id,
                        expected_worker_epoch: Some(bound),
                        ..
                    } if session_id == &worker.session_id && bound != &worker.worker_epoch => {
                        Some((key.clone(), version, cmd.clone()))
                    }
                    _ => None,
                }
            })
            .collect()
    };
    for (key, version, cmd) in superseded {
        if answer_is_due(shared, &key, &cmd) {
            end_unanswered_notice(shared, &worker.session_id, key, version);
            continue;
        }
        park_and_retire_ambiguous_pending(
            shared,
            &worker.session_id,
            &key,
            version,
            cmd,
            "prompt delivery across worker change is unresolved; retained as draft",
            Some(worker),
        );
    }
}

/// Preserve unresolved ordinary (non-`call-notice:`) prompts when a
/// `RemoteRuntime` disconnects: unattempted prompts roll back optimistic
/// revivals and return to the queue; already-attempted prompts park as drafts. So does
/// a notice whose worker was replaced: the next connection does not know that it still
/// waits for an answer.
pub(in crate::remote_runtime) fn recover_pending_prompts_on_disconnect(shared: &Shared) {
    let entries: Vec<(String, u64, CoreCommand, bool)> = {
        let pending = shared.pending.lock();
        let attempted = shared.attempted_sends.lock();
        let fenced = shared.fenced_commands.lock();
        pending
            .iter_with_versions()
            .filter_map(|(key, version, cmd)| {
                if fenced.contains(key) {
                    return None;
                }
                let CoreCommand::Prompt { cmid, .. } = cmd else {
                    return None;
                };
                let attempted = attempted.contains(key);
                let notice = cmid.as_deref().is_some_and(is_runtime_ledger_notice_cmid);
                if notice && !attempted {
                    return None;
                }
                Some((key.clone(), version, cmd.clone(), attempted))
            })
            .collect()
    };
    let disconnect_reason =
        "Machine connection dropped while prompt delivery was unresolved; retained as draft";
    for (key, version, cmd, was_attempted) in entries {
        let Some(session_id) = cmd.session_id().map(str::to_owned) else {
            continue;
        };
        if is_notice(&cmd) && !bound_to_former_worker(shared, &session_id, &cmd) {
            continue;
        }
        if was_attempted {
            park_and_retire_ambiguous_pending(
                shared,
                &session_id,
                &key,
                version,
                cmd,
                disconnect_reason,
                None,
            );
        } else {
            let removed = {
                let mut pending = shared.pending.lock();
                let removed = pending.remove_if_version(&key, version);
                if removed.is_some() {
                    shared.sent.lock().remove(&key);
                    shared.attempted_sends.lock().remove(&key);
                    shared.retransmitted_sends.lock().remove(&key);
                    shared.fenced_commands.lock().remove(&key);
                }
                removed
            };
            let Some(removed_cmd) = removed else {
                continue;
            };
            let cmid = match &removed_cmd {
                CoreCommand::Prompt { cmid, .. } => cmid.clone(),
                _ => None,
            };
            let has_live_worker = shared.workers.lock().get(&session_id).is_some_and(|w| {
                w.has_connected_owner()
                    && !matches!(w.state, WorkerState::Exited | WorkerState::Crashed)
            });
            let was_optimistic_revival =
                !has_live_worker && shared.optimistic_revivals.lock().remove(&session_id);
            if was_optimistic_revival && shared.hub.status(&session_id) == Some(Status::Starting) {
                shared.hub.set_status(&session_id, Status::Exited, None);
            }
            let reason = "Machine runtime disconnected before prompt handoff; returned to queue";
            // Its actor keeps the same wait by itself.
            let end = never_left(crate::core::MACHINE_CONNECTION_WAIT, true);
            if (shared.hub).end_actor_prompt(&session_id, Of::Command(&key), end) {
                super::super::prompt_tracking::retire_command(shared, &session_id, &key);
                (shared.hub).broadcast_error(Some(session_id), reason.to_owned());
                continue;
            }
            if let Some(cmid) = &cmid {
                shared.hub.returns_to_wait(&session_id, cmid);
            }
            requeue_rejected_command(
                shared,
                &session_id,
                Some(removed_cmd),
                Some(reason.to_owned()),
            );
            // The handoff ended the prompt's wait. Without a new one nothing
            // sends it again while the session has no worker. The row comes
            // first: a crash in between leaves a queued prompt, never a retry
            // that could send the next prompt past this one.
            let wait = crate::core::MACHINE_CONNECTION_WAIT;
            match &cmid {
                Some(cmid) => shared.hub.returned_to_wait(&session_id, wait, cmid),
                None => shared.hub.wait_for_dispatch(&session_id, wait, None),
            }
        }
    }
}

pub(in crate::remote_runtime) fn set_connected(shared: &Shared, value: bool) {
    let _projection_guard = shared.projection_fence.lock();
    shared.connected.store(value, Ordering::Release);
}

pub(in crate::remote_runtime) fn set_connected_if_active(shared: &Shared) {
    let projection_guard = shared.projection_fence.lock();
    if !*projection_guard && !shared.shutdown.load(Ordering::Acquire) {
        shared.connected.store(true, Ordering::Release);
    }
}

pub(super) fn reconcile_idle_guard_for_snapshot(
    shared: &Shared,
    session_id: &str,
    worker: &WorkerSnapshot,
) {
    let projection_guard = shared.projection_fence.lock();
    if !*projection_guard
        && shared.connected.load(Ordering::Acquire)
        && !shared.shutdown.load(Ordering::Acquire)
    {
        let guard = super::super::idle_snapshot_guard(shared, worker);
        super::super::reconcile_idle_guard(shared, session_id, guard);
    }
}
