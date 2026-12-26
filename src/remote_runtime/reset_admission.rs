//! A cross-release reset waits, with its stop, for its own MCP launch plan.
//!
//! `reset` declares the replacement adopt-only before the reset stop. During a
//! Provider update that declaration still carries the MCP plan of the release
//! it replaces: the plan for the new release is prepared asynchronously once
//! the session names it. Admission rejected the stale declaration but still
//! sent the stop, so the Machine relaunched the old release from its cached
//! declaration and the Controller declined that worker. Every MCP-bound
//! session stalled about four minutes per automatic update (five times on OVH
//! in a week). The declaration and its stop now wait together, bounded, and
//! leave with the plan of the release they declare.
//!
//! A same-release reload waits the same way. The plan owner is bound to the
//! worker it observed, and a resetting worker is no longer observable, so the
//! reload's own declaration resolves no plan until the recovery pass prepares
//! a fresh owner. Admission denied it while its stop still left, and the
//! Machine relaunched from a cached declaration that MCP launch refuses
//! (2026-11-20, sess-1795152728753 crashed on every reload). A declaration
//! that admission still denies now cancels its reset: the stop never leaves
//! and the running worker is kept.

use super::{
    CoreCommand, Duration, HashMap, HashSet, Mutex, Result, Shared, StartSession, Status,
    WorkerSnapshot, WorkerState,
};

/// Longer than the MCP launch recovery pass needs (5-second ticks); after it
/// the declaration meets ordinary admission, as before.
const PLAN_WAIT: Duration = Duration::from_secs(60);
const RECHECK: Duration = Duration::from_secs(2);
const ROLLBACK_ACK_TIMEOUT: Duration = Duration::from_secs(5);
const CANCEL_REASON: &str =
    "Worker launch admission denied; the reload was cancelled and the current worker keeps running";
const CLEARED_CANCEL_DETAIL: &str = "The conversation was cleared, but its fresh agent could not start yet; send a message or Retry to start it";
const MISMATCH_CANCEL_DETAIL: &str = "Worker launch admission denied; the reload was cancelled and the surviving worker no longer matches the session release";
const STALE_MCP_CANCEL_DETAIL: &str = "Worker launch admission denied; the reload was cancelled and the current worker's MCP launch policy is no longer current";

static WAITING: std::sync::LazyLock<Mutex<HashMap<String, std::time::Instant>>> =
    std::sync::LazyLock::new(Default::default);

/// The command to admit now, or `None` while it waits. `deferred` holds the
/// sessions whose reset declaration waits in this pass (it is ordered first).
pub(super) fn current(
    shared: &Shared,
    key: &str,
    version: u64,
    command: CoreCommand,
    deferred: &mut HashSet<String>,
) -> Option<CoreCommand> {
    // Everything ordered behind a waiting declaration (its reset stop, the
    // configuration replay) waits with it; a cancellation or an ordinary stop
    // still reaches the running worker.
    let urgent = match &command {
        CoreCommand::StopSession { command_id, .. } => !command_id.starts_with("reset-"),
        CoreCommand::Cancel { .. }
        | CoreCommand::CancelSubagent { .. }
        | CoreCommand::CancelAcpTerminal { .. }
        | CoreCommand::QuiesceAccountSession { .. } => true,
        _ => false,
    };
    if !urgent && command.session_id().is_some_and(|id| deferred.contains(id)) {
        return None;
    }
    let mut session = match command {
        CoreCommand::EnsureSession { session }
            if session.adopt_only && shared.resetting.lock().contains(&session.session_id) =>
        {
            session
        }
        command => return Some(command),
    };
    if shared.pending.lock().version(key) != Some(version) {
        deferred.insert(session.session_id);
        return None;
    }
    let id = session.session_id.clone();
    let Some(meta) = shared.hub.session_info(&id).map(|info| info.meta) else {
        return Some(CoreCommand::EnsureSession { session });
    };
    let Ok(plan) = crate::controller_hooks::launch_mcp(&shared.hub, &meta) else {
        let since = *WAITING
            .lock()
            .entry(id.clone())
            .or_insert_with(std::time::Instant::now);
        if since.elapsed() >= PLAN_WAIT {
            WAITING.lock().remove(&id);
            return Some(CoreCommand::EnsureSession { session });
        }
        if deferred.is_empty() {
            let notify = shared.notify.clone();
            tokio::spawn(async move {
                tokio::time::sleep(RECHECK).await;
                let _ = notify.send(());
            });
        }
        tracing::info!(session = %id, "reset declaration waits for its release's MCP launch plan");
        deferred.insert(id);
        return None;
    };
    WAITING.lock().remove(&id);
    // Only the plan of the very release this declaration names, and only if
    // this exact pending version has not been superseded since the snapshot.
    if plan != session.mcp_plan
        && meta.provider_version == session.provider_version
        && meta.provider_generation_digest == session.provider_generation_digest
        && meta.provider_auth_generation == session.provider_auth_generation
        && meta.provider_account_id == session.provider_account_id
    {
        session.mcp_plan = plan;
        if !shared.pending.lock().update_if_version(
            key,
            version,
            CoreCommand::EnsureSession {
                session: session.clone(),
            },
        ) {
            deferred.insert(id);
            return None;
        }
        if let Some(declared) = shared.declarations.lock().get_mut(&id).filter(|declared| {
            declared.provider_version == session.provider_version
                && declared.provider_generation_digest == session.provider_generation_digest
                && declared.provider_auth_generation == session.provider_auth_generation
                && declared.provider_account_id == session.provider_account_id
                && declared.cwd == session.cwd
        }) {
            declared.mcp_plan.clone_from(&session.mcp_plan);
        }
    }
    Some(CoreCommand::EnsureSession { session })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelOutcome {
    Cancelled,
    Superseded,
}

/// Atomically stage a reset's adopt-only declaration and `reset-...` stop while
/// retiring any superseded reset stops for the same session (R2-M1, R2-H6).
/// Unattempted superseded stops are removed; already-sent/attempted superseded
/// stops are fenced so they remain only for ACK tracking and can never be
/// re-sent without their declaration.
pub(super) fn stage_reset_commands(
    shared: &Shared,
    session_id: &str,
    ensure_key: String,
    ensure_cmd: CoreCommand,
    command_id: String,
    stop_cmd: CoreCommand,
) {
    let mut pending = shared.pending.lock();
    let mut sent = shared.sent.lock();
    let attempted = shared.attempted_sends.lock();
    let mut fenced = shared.fenced_commands.lock();
    let mut active = shared.active_reset_commands.lock();
    let mut active_ensure_versions = shared.active_reset_ensure_versions.lock();
    let mut sent_ensure_versions = shared.sent_ensure_versions.lock();
    let mut accepted_ensure_versions = shared.accepted_reset_ensure_versions.lock();

    let mut superseded_unattempted = Vec::new();
    let mut superseded_attempted = Vec::new();
    for (key, cmd) in pending.iter() {
        if matches!(
            cmd,
            CoreCommand::StopSession {
                session_id: owner,
                command_id: cid,
            } if owner == session_id && cid.starts_with("reset-")
        ) {
            if sent.contains(key) || attempted.contains(key) {
                superseded_attempted.push(key.clone());
            } else {
                superseded_unattempted.push(key.clone());
            }
        }
    }
    for key in superseded_unattempted {
        pending.remove(&key);
        fenced.remove(&key);
    }
    for key in superseded_attempted {
        fenced.insert(key);
    }

    sent.remove(&ensure_key);
    fenced.remove(&ensure_key);
    let ensure_version = pending.insert(ensure_key, ensure_cmd);
    sent.remove(&command_id);
    fenced.remove(&command_id);
    pending.insert(command_id.clone(), stop_cmd);
    active.insert(session_id.to_owned(), command_id);
    active_ensure_versions.insert(session_id.to_owned(), ensure_version);
    sent_ensure_versions.remove(session_id);
    accepted_ensure_versions.remove(session_id);
}

/// True ONLY when `command_id` is the current active reset stop for `session_id`
/// AND its exact paired adopt-only `EnsureSession` version received an explicit
/// correlated acceptance ACK from the Machine broker on the current connection
/// (R2-H6, R3-M17).
pub(super) fn reset_stop_paired_and_sent(
    shared: &Shared,
    session_id: &str,
    command_id: &str,
) -> bool {
    let active = shared.active_reset_commands.lock();
    let active_versions = shared.active_reset_ensure_versions.lock();
    let accepted_versions = shared.accepted_reset_ensure_versions.lock();
    active.get(session_id).map(String::as_str) == Some(command_id)
        && active_versions
            .get(session_id)
            .is_some_and(|expected| accepted_versions.get(session_id) == Some(expected))
}

enum EnsureAckAction {
    Ignore,
    AcceptedWake,
    CancelReset {
        removed: Option<Box<CoreCommand>>,
        denied_session: Box<StartSession>,
        stop_id: String,
        cancel_gen: u64,
    },
    RejectGeneric {
        removed: Option<Box<CoreCommand>>,
    },
}

fn fallback_denied_session(
    shared: &Shared,
    session_id: &str,
    removed: Option<&CoreCommand>,
) -> StartSession {
    match removed {
        Some(CoreCommand::EnsureSession { session }) => session.clone(),
        _ => shared
            .declarations
            .lock()
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| StartSession {
                account_scope: None,
                agent_no: None,
                session_id: session_id.to_owned(),
                provider: String::new(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: crate::provider_account::ProviderAccountId::default(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: String::new(),
                agent_session_id: None,
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: String::new(),
                fallback_for: None,
                adopt_only: true,
                execution_binding: None,
                extensions: None,
                mcp_plan: None,
                native_fork: None,
                subagent_policy: None,
                swarm_policy: None,
                workflow_agent_policy: None,
                delegation_launch: None,
                initial_config_preferences: None,
            }),
    }
}

#[allow(clippy::too_many_lines)] // Keep the correlated ensure ACK classification under one canonical lock section.
fn classify_ensure_command_ack(
    shared: &Shared,
    session_id: &str,
    ensure_key: &str,
    synthetic_version: Option<u64>,
    accepted: bool,
) -> EnsureAckAction {
    let resetting = shared.resetting.lock();
    let mut pending = shared.pending.lock();
    let mut sent = shared.sent.lock();
    let mut attempted = shared.attempted_sends.lock();
    let mut fenced = shared.fenced_commands.lock();
    let mut active_resets = shared.active_reset_commands.lock();
    let mut active_ensure_versions = shared.active_reset_ensure_versions.lock();
    let mut sent_ensure_versions = shared.sent_ensure_versions.lock();
    let mut accepted_ensure_versions = shared.accepted_reset_ensure_versions.lock();
    let mut active_owners = shared.active_reset_owners.lock();

    if pending
        .get(ensure_key)
        .is_some_and(|cmd| cmd.session_id().is_some_and(|owner| owner != session_id))
    {
        return EnsureAckAction::Ignore;
    }
    let pending_version = pending.version(ensure_key);
    let sent_version = sent_ensure_versions.get(session_id).copied();
    let acked_version = match synthetic_version {
        Some(v) => (pending_version == Some(v)).then_some(v),
        None => sent_version.or_else(|| {
            sent.contains(ensure_key)
                .then_some(pending_version)
                .flatten()
        }),
    };
    let Some(acked_version) = acked_version else {
        if !accepted
            && synthetic_version.is_none()
            && !resetting.contains(session_id)
            && !active_ensure_versions.contains_key(session_id)
        {
            sent.remove(ensure_key);
            attempted.remove(ensure_key);
            shared.retransmitted_sends.lock().remove(ensure_key);
            fenced.remove(ensure_key);
            return EnsureAckAction::RejectGeneric {
                removed: pending.remove(ensure_key).map(Box::new),
            };
        }
        return EnsureAckAction::Ignore;
    };
    if pending_version.is_some_and(|cur| cur != acked_version) {
        if sent_version == Some(acked_version) {
            sent_ensure_versions.remove(session_id);
        }
        return EnsureAckAction::Ignore;
    }
    if accepted {
        if resetting.contains(session_id)
            && active_ensure_versions.get(session_id) == Some(&acked_version)
        {
            // Keep the paired adopt-only EnsureSession in `pending` + `sent`
            // until the reset finishes so a reconnect before the stop settles
            // re-stages the replacement declaration before re-dispatching stop.
            accepted_ensure_versions.insert(session_id.to_owned(), acked_version);
            return EnsureAckAction::AcceptedWake;
        }
        if sent_version == Some(acked_version) {
            sent_ensure_versions.remove(session_id);
        }
        if pending_version == Some(acked_version) {
            pending.remove(ensure_key);
            sent.remove(ensure_key);
            attempted.remove(ensure_key);
            shared.retransmitted_sends.lock().remove(ensure_key);
            fenced.remove(ensure_key);
        }
        return EnsureAckAction::Ignore;
    }
    if sent_version == Some(acked_version) {
        sent_ensure_versions.remove(session_id);
    }
    if accepted_ensure_versions.get(session_id) == Some(&acked_version) {
        accepted_ensure_versions.remove(session_id);
    }
    let removed = if pending_version == Some(acked_version) {
        sent.remove(ensure_key);
        attempted.remove(ensure_key);
        shared.retransmitted_sends.lock().remove(ensure_key);
        fenced.remove(ensure_key);
        pending.remove(ensure_key).map(Box::new)
    } else {
        None
    };
    if resetting.contains(session_id)
        && active_ensure_versions.get(session_id) == Some(&acked_version)
        && let Some(stop_id) = active_resets.get(session_id).cloned()
        && stop_id.starts_with("reset-")
        && matches!(
            pending.get(&stop_id),
            Some(CoreCommand::StopSession {
                session_id: id,
                command_id,
            }) if id == session_id && command_id == &stop_id
        )
    {
        active_ensure_versions.remove(session_id);
        if !sent.contains(&stop_id) && !attempted.contains(&stop_id) {
            pending.remove(&stop_id);
            sent.remove(&stop_id);
            attempted.remove(&stop_id);
            shared.retransmitted_sends.lock().remove(&stop_id);
            fenced.remove(&stop_id);
            active_resets.remove(session_id);
            let cancel_gen = shared
                .reset_generation
                .fetch_add(1, super::Ordering::AcqRel)
                + 1;
            active_owners.insert(session_id.to_owned(), cancel_gen);
            let denied_session = Box::new(fallback_denied_session(
                shared,
                session_id,
                removed.as_deref(),
            ));
            EnsureAckAction::CancelReset {
                removed,
                denied_session,
                stop_id,
                cancel_gen,
            }
        } else {
            fenced.insert(stop_id);
            EnsureAckAction::RejectGeneric { removed }
        }
    } else {
        EnsureAckAction::RejectGeneric { removed }
    }
}

/// Correlate an `ensure:<session_id>` `CommandAck` (wire or synthetic
/// unsupported-command) to its exact pending/sent version (R3-M15, R3-M17).
/// - On `accepted == true`, records explicit acceptance for the matching active
///   reset version and wakes the command pump to dispatch the paired stop.
/// - On `accepted == false`, cancels the exact unattempted reset pair (or
///   fences an already-attempted stop for authoritative reconciliation) instead
///   of removing `ensure:<sid>` and leaving the reset stranded.
pub(super) async fn handle_ensure_command_ack(
    shared: &std::sync::Arc<Shared>,
    session_id: &str,
    synthetic_version: Option<u64>,
    accepted: bool,
    reason: Option<&str>,
) {
    let ensure_key = format!("ensure:{session_id}");
    match classify_ensure_command_ack(shared, session_id, &ensure_key, synthetic_version, accepted)
    {
        EnsureAckAction::Ignore => {}
        EnsureAckAction::AcceptedWake => {
            let _ = shared.notify.send(());
        }
        EnsureAckAction::CancelReset {
            removed,
            denied_session,
            stop_id,
            cancel_gen,
        } => {
            let target = (
                denied_session.provider_version.as_str(),
                denied_session.provider_generation_digest.as_str(),
            );
            if cancel_claimed_reset(shared, session_id, target, &stop_id, cancel_gen, None).await
                == CancelOutcome::Superseded
            {
                return;
            }
            super::apply_command_ack(
                shared,
                session_id.to_owned(),
                ensure_key,
                false,
                Some(reason.unwrap_or(CANCEL_REASON).to_owned()),
                removed.map(|cmd| *cmd),
                false,
            )
            .await;
        }
        EnsureAckAction::RejectGeneric { removed } => {
            super::apply_command_ack(
                shared,
                session_id.to_owned(),
                ensure_key,
                false,
                reason.map(str::to_owned),
                removed.map(|cmd| *cmd),
                false,
            )
            .await;
        }
    }
}

/// Strictly verify that `worker` is a connected, non-terminal worker whose
/// launch specification and native conversation identity still match Hub's
/// current session metadata (for both default and named accounts), and that no
/// terminal or ownerless observation arrived for this epoch during reset (R2-M3).
fn kept_worker_matches_hub(shared: &Shared, worker: &WorkerSnapshot) -> bool {
    if !worker.has_connected_owner()
        || matches!(worker.state, WorkerState::Exited | WorkerState::Crashed)
        || super::snapshot::is_reset_terminated_epoch(
            shared,
            &worker.session_id,
            &worker.worker_epoch,
        )
    {
        return false;
    }
    let Some(launch) = worker.launch.as_ref() else {
        return false;
    };
    let Some(meta) = shared
        .hub
        .session_info(&worker.session_id)
        .map(|info| info.meta)
    else {
        return false;
    };
    launch.session_id == meta.id
        && launch.provider == meta.provider
        && launch.provider_account_id == meta.provider_account_id
        && launch.provider_version == meta.provider_version
        && launch.provider_generation_digest == meta.provider_generation_digest
        && launch.provider_auth_generation == meta.provider_auth_generation
        && launch.cwd == meta.cwd
        && launch.execution_binding == meta.execution_binding
        && launch.system == meta.system
        && launch.provider_behavior == meta.provider_behavior
        && (meta.agent_session_id.is_none() || worker.agent_session_id == meta.agent_session_id)
}

fn settle_denied_steer(shared: &Shared, command: Option<&CoreCommand>, attempted: bool) {
    if let Some(CoreCommand::Steer {
        session_id, cmid, ..
    }) = command
    {
        super::notice_recovery::settle_rejected_steer(shared, session_id, cmid, !attempted);
    }
}

/// Admission denied `command` before writing it. Atomically claim only the
/// exact pending `(key, version)` (and, for an adopt-only reset declaration,
/// its exact unsent, unattempted active reset stop) before running any async
/// rollback or rejection effects so a stale denial can never consume a newer
/// reset or remove its declaration (R2-H6, R2-M2).
pub(super) async fn denied(
    shared: &std::sync::Arc<Shared>,
    key: String,
    version: u64,
    command: &CoreCommand,
) -> Result<()> {
    let Some(session_id) = command.session_id().map(str::to_owned) else {
        return Ok(());
    };
    // Canonical lock order:
    // `resetting` -> `pending` -> `sent` -> `attempted_sends` -> `fenced_commands` -> `active_reset_commands`.
    let (removed, claimed_reset, attempted_delivery) = {
        let resetting = shared.resetting.lock();
        let mut pending = shared.pending.lock();
        if shared.shutdown.load(super::Ordering::Acquire) || pending.version(&key) != Some(version)
        {
            return Ok(());
        }
        let mut sent = shared.sent.lock();
        let mut attempted = shared.attempted_sends.lock();
        let mut fenced = shared.fenced_commands.lock();
        if fenced.contains(&key) {
            return Ok(());
        }
        let mut active_resets = shared.active_reset_commands.lock();
        let mut active_ensure_versions = shared.active_reset_ensure_versions.lock();
        let mut sent_ensure_versions = shared.sent_ensure_versions.lock();
        let mut accepted_ensure_versions = shared.accepted_reset_ensure_versions.lock();
        let mut active_owners = shared.active_reset_owners.lock();

        let removed = pending.remove(&key);
        sent.remove(&key);
        let attempted_delivery = attempted.remove(&key);
        shared.retransmitted_sends.lock().remove(&key);
        fenced.remove(&key);
        if sent_ensure_versions.get(&session_id) == Some(&version) {
            sent_ensure_versions.remove(&session_id);
        }
        if accepted_ensure_versions.get(&session_id) == Some(&version) {
            accepted_ensure_versions.remove(&session_id);
        }

        let claimed_reset = if let Some(CoreCommand::EnsureSession { session }) = &removed
            && session.adopt_only
            && resetting.contains(&session_id)
            && active_ensure_versions.get(&session_id) == Some(&version)
            && let Some(stop_id) = active_resets.get(&session_id).cloned()
            && stop_id.starts_with("reset-")
            && matches!(
                pending.get(&stop_id),
                Some(CoreCommand::StopSession {
                    session_id: id,
                    command_id,
                }) if id == &session_id && command_id == &stop_id
            ) {
            active_ensure_versions.remove(&session_id);
            if !sent.contains(&stop_id) && !attempted.contains(&stop_id) {
                pending.remove(&stop_id);
                sent.remove(&stop_id);
                attempted.remove(&stop_id);
                shared.retransmitted_sends.lock().remove(&stop_id);
                fenced.remove(&stop_id);
                active_resets.remove(&session_id);
                let cancel_gen = shared
                    .reset_generation
                    .fetch_add(1, super::Ordering::AcqRel)
                    + 1;
                active_owners.insert(session_id.clone(), cancel_gen);
                Some((session.clone(), stop_id, cancel_gen))
            } else {
                // Stop was already attempted on a prior transport write (e.g.
                // reconnect): retain it for ACK/reconciliation only and fence
                // it so `send_pending` never re-emits it without its
                // declaration (R2-H6).
                fenced.insert(stop_id);
                None
            }
        } else {
            None
        };
        (removed, claimed_reset, attempted_delivery)
    };
    settle_denied_steer(shared, removed.as_ref(), attempted_delivery);
    // Only this write was denied. The agent may have the prompt from an earlier one.
    let parked = match &removed {
        Some(prompt @ CoreCommand::Prompt { .. }) if attempted_delivery => {
            super::notice_recovery::park_ambiguous_prompt_command(
                shared,
                &session_id,
                prompt.clone(),
                "the agent may already have this prompt, which was sent before; retained as draft \
                 (Worker launch admission denied)",
            );
            true
        }
        _ => false,
    };
    let reason = if let Some((denied_session, stop_id, cancel_gen)) = claimed_reset {
        let target = (
            denied_session.provider_version.as_str(),
            denied_session.provider_generation_digest.as_str(),
        );
        if cancel_claimed_reset(shared, &session_id, target, &stop_id, cancel_gen, None).await
            == CancelOutcome::Superseded
        {
            return Ok(());
        }
        CANCEL_REASON
    } else {
        "Worker launch admission denied"
    };
    super::apply_command_ack(
        shared,
        session_id,
        key,
        false,
        Some(reason.into()),
        removed,
        parked,
    )
    .await;
    Ok(())
}

/// Handle a Machine `CommandAck { accepted: false, reason: "reset_refused_before_effect: ..." }`
/// for the active reset stop: the Machine proved the old worker was untouched,
/// authorizing a guarded rollback even though `phase == StopAttempted` (R2-M4).
pub(super) async fn cancel_pre_effect_stop_refusal(
    shared: &std::sync::Arc<Shared>,
    session_id: &str,
    stop_id: &str,
) {
    let claimed = {
        let resetting = shared.resetting.lock();
        let mut pending = shared.pending.lock();
        let mut sent = shared.sent.lock();
        let mut attempted = shared.attempted_sends.lock();
        let mut fenced = shared.fenced_commands.lock();
        if shared.shutdown.load(super::Ordering::Acquire) || !resetting.contains(session_id) {
            None
        } else {
            let mut active_resets = shared.active_reset_commands.lock();
            if active_resets.get(session_id).map(String::as_str) == Some(stop_id) {
                active_resets.remove(session_id);
                let ensure_ver = shared
                    .active_reset_ensure_versions
                    .lock()
                    .remove(session_id);
                let mut sent_ensure_versions = shared.sent_ensure_versions.lock();
                shared
                    .accepted_reset_ensure_versions
                    .lock()
                    .remove(session_id);
                if let Some(ensure_ver) = ensure_ver {
                    let ensure_key = format!("ensure:{session_id}");
                    if pending.version(&ensure_key) == Some(ensure_ver) {
                        pending.remove(&ensure_key);
                        sent.remove(&ensure_key);
                        attempted.remove(&ensure_key);
                        shared.retransmitted_sends.lock().remove(&ensure_key);
                        fenced.remove(&ensure_key);
                        if sent_ensure_versions.get(session_id) == Some(&ensure_ver) {
                            sent_ensure_versions.remove(session_id);
                        }
                    }
                }
                let cancel_gen = shared
                    .reset_generation
                    .fetch_add(1, super::Ordering::AcqRel)
                    + 1;
                shared
                    .active_reset_owners
                    .lock()
                    .insert(session_id.to_owned(), cancel_gen);
                Some(cancel_gen)
            } else {
                None
            }
        }
    };
    let Some(cancel_gen) = claimed else {
        return;
    };
    let target = shared
        .declarations
        .lock()
        .get(session_id)
        .map(|decl| {
            (
                decl.provider_version.clone(),
                decl.provider_generation_digest.clone(),
            )
        })
        .or_else(|| {
            shared.hub.session_info(session_id).map(|info| {
                (
                    info.meta.provider_version,
                    info.meta.provider_generation_digest,
                )
            })
        })
        .unwrap_or_default();
    let _ = cancel_claimed_reset(
        shared,
        session_id,
        (&target.0, &target.1),
        stop_id,
        cancel_gen,
        Some(stop_id),
    )
    .await;
}

pub(super) enum ResetAckDisposition {
    Superseded,
    Handled,
    Completed,
}

pub(super) async fn complete_current_reset_ack(
    shared: &super::Arc<Shared>,
    session_id: &str,
    command_id: &str,
    accepted: bool,
    reason: Option<&str>,
) -> ResetAckDisposition {
    if !accepted
        && reason.is_some_and(|r| {
            r.starts_with(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_PREFIX)
        })
    {
        let matches_active = shared
            .active_reset_commands
            .lock()
            .get(session_id)
            .is_some_and(|active| active == command_id);
        if !matches_active {
            return ResetAckDisposition::Superseded;
        }
        cancel_pre_effect_stop_refusal(shared, session_id, command_id).await;
        return ResetAckDisposition::Handled;
    }
    // R3-M12: atomically verify ownership of `command_id` and capture the
    // owning reset generation + Hub lifecycle revision in one critical section
    // before mutating any state so a stale ACK can never dismantle or overwrite
    // a newer reset/reload.
    let claimed = {
        let mut resetting = shared.resetting.lock();
        let mut pending = shared.pending.lock();
        let mut sent = shared.sent.lock();
        let mut attempted = shared.attempted_sends.lock();
        let mut fenced = shared.fenced_commands.lock();
        let mut active_commands = shared.active_reset_commands.lock();
        if active_commands.get(session_id).map(String::as_str) == Some(command_id) {
            let status_rev = shared.hub.status_revision(session_id);
            resetting.remove(session_id);
            active_commands.remove(session_id);
            let ensure_ver = shared
                .active_reset_ensure_versions
                .lock()
                .remove(session_id);
            let mut sent_ensure_versions = shared.sent_ensure_versions.lock();
            shared
                .accepted_reset_ensure_versions
                .lock()
                .remove(session_id);
            if let Some(ensure_ver) = ensure_ver {
                let ensure_key = format!("ensure:{session_id}");
                if pending.version(&ensure_key) == Some(ensure_ver) {
                    pending.remove(&ensure_key);
                    sent.remove(&ensure_key);
                    attempted.remove(&ensure_key);
                    shared.retransmitted_sends.lock().remove(&ensure_key);
                    fenced.remove(&ensure_key);
                    if sent_ensure_versions.get(session_id) == Some(&ensure_ver) {
                        sent_ensure_versions.remove(session_id);
                    }
                }
            }
            drop(sent_ensure_versions);
            let owner_gen = shared.active_reset_owners.lock().get(session_id).copied();
            let replacement = shared
                .reset_replacements
                .lock()
                .remove(session_id)
                .and_then(|(_, pending)| pending);
            if accepted {
                shared.workers.lock().remove(session_id);
            }
            Some((owner_gen, status_rev, replacement))
        } else {
            None
        }
    };
    let Some((owner_gen, status_rev, replacement)) = claimed else {
        return ResetAckDisposition::Superseded;
    };
    let owner_still_matches = || {
        owner_gen.is_none_or(|expected| {
            shared.active_reset_owners.lock().get(session_id) == Some(&expected)
        })
    };
    if accepted && owner_still_matches() {
        super::notice_recovery::retire_unbound_prompts_after_reset(shared, session_id);
    }
    if accepted && let Some(worker) = replacement {
        super::adopt_snapshot(shared, &worker).await;
    } else if owner_still_matches() {
        let _ = shared.hub.set_status_if_revision(
            session_id,
            status_rev,
            if accepted {
                Status::Starting
            } else {
                Status::Crashed
            },
            None,
        );
    }
    if let Some(expected) = owner_gen {
        let mut owners = shared.active_reset_owners.lock();
        if owners.get(session_id) == Some(&expected) {
            owners.remove(session_id);
        }
    }
    ResetAckDisposition::Completed
}

enum RollbackAwaitOutcome {
    Ready(bool),
    Superseded,
}

fn cancellation_owner_still_active(shared: &Shared, session_id: &str, cancel_gen: u64) -> bool {
    !shared.shutdown.load(super::Ordering::Acquire)
        && shared.active_reset_owners.lock().get(session_id) == Some(&cancel_gen)
}

async fn await_provider_reload_rollback(
    shared: &Shared,
    session_id: &str,
    kept: Option<&WorkerSnapshot>,
    expected_target: (&str, &str),
    cleared: bool,
    cancel_gen: u64,
    pre_effect_stop_id: Option<&str>,
) -> RollbackAwaitOutcome {
    // Every reload takes the ownership before it begins. So while the ownership is
    // still that of this cancellation, the record is not of a newer reload.
    let operation = shared.hub.provider_reload_operation(session_id);
    if !cancellation_owner_still_active(shared, session_id, cancel_gen) {
        return RollbackAwaitOutcome::Superseded;
    }
    match shared.hub.prepare_provider_reload_rollback(
        session_id,
        kept,
        expected_target,
        operation.as_deref(),
        cleared,
        pre_effect_stop_id,
    ) {
        crate::core::PrepareProviderReloadRollback::Superseded => RollbackAwaitOutcome::Superseded,
        crate::core::PrepareProviderReloadRollback::NotApplicable
        | crate::core::PrepareProviderReloadRollback::AppliedWithoutStore => {
            if cancellation_owner_still_active(shared, session_id, cancel_gen) {
                RollbackAwaitOutcome::Ready(true)
            } else {
                RollbackAwaitOutcome::Superseded
            }
        }
        crate::core::PrepareProviderReloadRollback::StoreRejected(reason) => {
            tracing::warn!(
                session = %session_id,
                %reason,
                "Provider reload rollback store write rejected; failing closed"
            );
            if cancellation_owner_still_active(shared, session_id, cancel_gen) {
                RollbackAwaitOutcome::Ready(false)
            } else {
                RollbackAwaitOutcome::Superseded
            }
        }
        crate::core::PrepareProviderReloadRollback::Pending(prepared, mut rx) => {
            match tokio::time::timeout(ROLLBACK_ACK_TIMEOUT, &mut rx).await {
                Ok(Ok(Ok(true))) => {
                    // SQL has already committed the pre-reload binding: commit
                    // Hub unconditionally when the target matches so Hub never
                    // diverges from SQL even if shutdown raced (R2-M2).
                    let latest_kept = shared.workers.lock().get(session_id).cloned();
                    let worker_for_commit = latest_kept.as_ref().or(kept);
                    let committed = worker_for_commit.is_some_and(|worker| {
                        shared
                            .hub
                            .commit_provider_reload_rollback(*prepared, worker)
                    });
                    if !cancellation_owner_still_active(shared, session_id, cancel_gen) {
                        return RollbackAwaitOutcome::Superseded;
                    }
                    RollbackAwaitOutcome::Ready(committed)
                }
                Ok(Ok(Ok(false))) => {
                    let active = cancellation_owner_still_active(shared, session_id, cancel_gen);
                    shared
                        .hub
                        .abort_provider_reload_rollback(*prepared, active, active);
                    if active {
                        RollbackAwaitOutcome::Ready(false)
                    } else {
                        RollbackAwaitOutcome::Superseded
                    }
                }
                Ok(Ok(Err(error))) => {
                    // R3-H8: the database may have committed the rollback and lost
                    // the reply. Keep the rollback uncertain and reconcile
                    // against live SQL by durable `operation_id` before
                    // settling; never drop uncertainty on an ambiguous error.
                    reconcile_ambiguous_rollback_error(
                        shared, session_id, kept, *prepared, cancel_gen, &error,
                    )
                    .await
                }
                Ok(Err(_)) => {
                    reconcile_ambiguous_rollback_error(
                        shared,
                        session_id,
                        kept,
                        *prepared,
                        cancel_gen,
                        "store writer dropped Provider reload rollback acknowledgment",
                    )
                    .await
                }
                Err(_) => {
                    // The FIFO writer may still commit the queued rollback
                    // after this timeout: keep the rollback uncertain (never
                    // clearing persisted intent via set_status) and reconcile
                    // Hub asynchronously once the writer settles (R2-H2).
                    spawn_uncertain_rollback_settlement(shared, session_id, kept, *prepared, rx);
                    if cancellation_owner_still_active(shared, session_id, cancel_gen) {
                        RollbackAwaitOutcome::Ready(false)
                    } else {
                        RollbackAwaitOutcome::Superseded
                    }
                }
            }
        }
    }
}

async fn reconcile_ambiguous_rollback_error(
    shared: &Shared,
    session_id: &str,
    kept: Option<&WorkerSnapshot>,
    prepared: crate::core::PreparedProviderReloadRollback,
    cancel_gen: u64,
    error: &str,
) -> RollbackAwaitOutcome {
    shared
        .hub
        .mark_provider_reload_rollback_uncertain(&prepared);
    let worker_for_reconcile = shared
        .workers
        .lock()
        .get(session_id)
        .cloned()
        .or_else(|| kept.cloned());
    let store = shared
        .native_store
        .lock()
        .as_ref()
        .map(|(_, store)| store.clone());
    if let (Some(store), Some(worker)) = (store, worker_for_reconcile) {
        let rollback_key = prepared.rollback_key();
        match store
            .session_provider_reload_state(session_id, &rollback_key)
            .await
        {
            Ok(Some((durable_ver, durable_dig, durable_auth, durable_setting))) => {
                match shared
                    .hub
                    .reconcile_uncertain_provider_reload_rollback_from_store(
                        &worker,
                        &durable_ver,
                        &durable_dig,
                        durable_auth,
                        durable_setting.as_ref(),
                    ) {
                    crate::core::UncertainRollbackReconcile::RestoredHub => {
                        return if cancellation_owner_still_active(shared, session_id, cancel_gen) {
                            RollbackAwaitOutcome::Ready(true)
                        } else {
                            RollbackAwaitOutcome::Superseded
                        };
                    }
                    crate::core::UncertainRollbackReconcile::StillPendingInStore => {
                        // The writer already exhausted retries and SQL still
                        // holds the target pin: Hub and SQL agree on target.
                        let active =
                            cancellation_owner_still_active(shared, session_id, cancel_gen);
                        shared
                            .hub
                            .abort_provider_reload_rollback(prepared, false, active);
                        return if active {
                            RollbackAwaitOutcome::Ready(false)
                        } else {
                            RollbackAwaitOutcome::Superseded
                        };
                    }
                    crate::core::UncertainRollbackReconcile::Superseded => {
                        return if cancellation_owner_still_active(shared, session_id, cancel_gen) {
                            RollbackAwaitOutcome::Ready(false)
                        } else {
                            RollbackAwaitOutcome::Superseded
                        };
                    }
                }
            }
            Ok(None) | Err(_) => {
                tracing::warn!(
                    session = %session_id,
                    %error,
                    "unable to confirm ambiguous rollback against SQL; retaining uncertain fence"
                );
            }
        }
    } else {
        tracing::warn!(
            session = %session_id,
            %error,
            "ambiguous rollback ACK error without live Store handle; retaining uncertain fence"
        );
    }
    if cancellation_owner_still_active(shared, session_id, cancel_gen) {
        RollbackAwaitOutcome::Ready(false)
    } else {
        RollbackAwaitOutcome::Superseded
    }
}

fn spawn_uncertain_rollback_settlement(
    shared: &Shared,
    session_id: &str,
    kept: Option<&WorkerSnapshot>,
    prepared: crate::core::PreparedProviderReloadRollback,
    rx: tokio::sync::oneshot::Receiver<Result<bool, String>>,
) {
    shared
        .hub
        .mark_provider_reload_rollback_uncertain(&prepared);
    let Some(worker_for_settlement) = shared
        .workers
        .lock()
        .get(session_id)
        .cloned()
        .or_else(|| kept.cloned())
    else {
        return;
    };
    let hub = shared.hub.clone();
    let store = shared
        .native_store
        .lock()
        .as_ref()
        .map(|(_, store)| store.clone());
    let sid = session_id.to_owned();
    tokio::spawn(async move {
        match rx.await {
            Ok(Ok(true)) => {
                hub.commit_provider_reload_rollback(prepared, &worker_for_settlement);
            }
            Ok(Ok(false)) => {
                hub.abort_provider_reload_rollback(prepared, true, true);
            }
            Ok(Err(_)) | Err(_) => {
                // R3-H8: reconcile ambiguous failure against live SQL by
                // durable operation ID; if SQL is unreachable, keep
                // `uncertain = true` so subsequent snapshots reconcile it.
                if let Some(store) = store
                    && let Ok(Some((ver, dig, auth, setting))) = store
                        .session_provider_reload_state(&sid, &prepared.rollback_key())
                        .await
                    && matches!(
                        hub.reconcile_uncertain_provider_reload_rollback_from_store(
                            &worker_for_settlement,
                            &ver,
                            &dig,
                            auth,
                            setting.as_ref(),
                        ),
                        crate::core::UncertainRollbackReconcile::StillPendingInStore
                    )
                {
                    hub.abort_provider_reload_rollback(prepared, false, true);
                }
            }
        }
    });
}

/// Finish cancelling a reset owned by versioned `cancel_gen`.
async fn cancel_claimed_reset(
    shared: &Shared,
    session_id: &str,
    expected_target: (&str, &str),
    stop_id: &str,
    cancel_gen: u64,
    pre_effect_stop_id: Option<&str>,
) -> CancelOutcome {
    WAITING.lock().remove(session_id);
    // Round 3 #7: if this cancelled reload had refreshed a recovery fence to
    // `AwaitingReplacement`, no CommandAck for the withdrawn stop will ever
    // arrive; transition that exact fence to `Failed` and return held prompts
    // through conditional requeue instead of stranding them forever.
    let _ = super::notice_recovery::fail_rejected_recovery_command(
        shared,
        session_id,
        stop_id,
        CANCEL_REASON,
    );
    let kept = shared
        .workers
        .lock()
        .get(session_id)
        .cloned()
        .filter(|worker| {
            !super::snapshot::is_reset_terminated_epoch(shared, session_id, &worker.worker_epoch)
        });
    // A Clear fenced the kept worker's context for good: it fails closed, and
    // the next prompt or Retry recycles the session into a fresh worker.
    let cleared = kept.as_ref().is_some_and(|worker| {
        !shared.hub.admit_runtime_epoch(
            session_id,
            &worker.worker_epoch,
            worker.agent_session_id.as_deref(),
        )
    });
    // If a cross-release Provider reload was cancelled before its stop left (or
    // refused by Machine before any effect), wait for SQL to confirm restoring
    // the surviving worker's exact pre-reload binding before updating Hub.
    let rollback_ok = match await_provider_reload_rollback(
        shared,
        session_id,
        kept.as_ref(),
        expected_target,
        cleared,
        cancel_gen,
        pre_effect_stop_id,
    )
    .await
    {
        RollbackAwaitOutcome::Ready(ok) => ok,
        RollbackAwaitOutcome::Superseded => return CancelOutcome::Superseded,
    };
    finalize_cancelled_reset(shared, session_id, cancel_gen, rollback_ok)
}

fn build_kept_declaration(shared: &Shared, worker: &WorkerSnapshot) -> Option<StartSession> {
    if !super::snapshot::admits_worker(shared, worker) {
        return None;
    }
    let mut session = worker.launch.clone()?;
    session.adopt_only = true;
    let current = shared
        .hub
        .session_info(&session.session_id)
        .map(|info| crate::controller_hooks::launch_extensions(&shared.hub, &info.meta));
    let declared = shared
        .declarations
        .lock()
        .get(&session.session_id)
        .and_then(|old| old.extensions.clone());
    session.extensions = current.or(session.extensions).or(declared);
    Some(session)
}

fn drain_unattempted_prompts_locked(
    pending: &mut super::PendingCommands,
    sent: &HashSet<String>,
    attempted: &HashSet<String>,
    session_id: &str,
) -> Vec<CoreCommand> {
    let mut rejected = Vec::new();
    pending.retain(|key, command| {
        if matches!(command, CoreCommand::Prompt { session_id: owner, .. } if owner == session_id)
            && !sent.contains(key)
            && !attempted.contains(key)
        {
            rejected.push(command.clone());
            false
        } else {
            true
        }
    });
    rejected
}

struct KeptCancelState {
    latest_kept: Option<WorkerSnapshot>,
    cleared: bool,
    binding_matches: bool,
    mcp_current: bool,
    restored_declaration: Option<StartSession>,
}

fn evaluate_kept_worker_for_cancel(
    shared: &Shared,
    session_id: &str,
    rollback_ok: bool,
) -> KeptCancelState {
    let latest_kept = shared
        .workers
        .lock()
        .get(session_id)
        .cloned()
        .filter(|worker| {
            !super::snapshot::is_reset_terminated_epoch(shared, session_id, &worker.worker_epoch)
        });
    let cleared = latest_kept.as_ref().is_some_and(|worker| {
        !shared.hub.admit_runtime_epoch(
            session_id,
            &worker.worker_epoch,
            worker.agent_session_id.as_deref(),
        )
    });
    let binding_matches = rollback_ok
        && !cleared
        && latest_kept
            .as_ref()
            .is_some_and(|worker| kept_worker_matches_hub(shared, worker));
    let mcp_current = binding_matches
        && latest_kept
            .as_ref()
            .and_then(|worker| worker.launch.as_ref())
            .is_some_and(|launch| {
                super::native_admission::mcp_launch_current(
                    &shared.hub,
                    &CoreCommand::EnsureSession {
                        session: launch.clone(),
                    },
                )
            });
    let restored_declaration = (binding_matches && mcp_current)
        .then(|| {
            latest_kept
                .as_ref()
                .and_then(|worker| build_kept_declaration(shared, worker))
        })
        .flatten();
    KeptCancelState {
        latest_kept,
        cleared,
        binding_matches,
        mcp_current,
        restored_declaration,
    }
}

#[allow(clippy::too_many_lines)] // Keep atomic cancel-ownership check and status/prompt settlement together.
fn finalize_cancelled_reset(
    shared: &Shared,
    session_id: &str,
    cancel_gen: u64,
    rollback_ok: bool,
) -> CancelOutcome {
    let state = evaluate_kept_worker_for_cancel(shared, session_id, rollback_ok);
    // Atomically verify `cancel_gen` still owns the session before dismantling
    // reset/replacement/declaration/startup state, capturing the Hub lifecycle
    // revision while still holding `cancel_gen` ownership so a newer reload
    // started in between can never have its status or rollback overwritten
    // (R2-M2, R2-H3, R3-M12).
    let (status_rev, status, detail, rejected_prompts, reject_reason, should_notify) = {
        let mut startups = shared.config_startups.lock();
        let recovery_fences = shared.recovery_fences.lock();
        let mut resetting = shared.resetting.lock();
        let mut pending = shared.pending.lock();
        let sent = shared.sent.lock();
        let attempted = shared.attempted_sends.lock();
        let active_owners = shared.active_reset_owners.lock();
        if shared.shutdown.load(super::Ordering::Acquire)
            || active_owners.get(session_id) != Some(&cancel_gen)
        {
            return CancelOutcome::Superseded;
        }
        let status_rev = shared.hub.status_revision(session_id);
        resetting.remove(session_id);
        shared.reset_replacements.lock().remove(session_id);
        let mut withdraw_prompts = || {
            if startups.remove(session_id) && !recovery_fences.contains_key(session_id) {
                drain_unattempted_prompts_locked(&mut pending, &sent, &attempted, session_id)
            } else {
                Vec::new()
            }
        };
        let (status, detail, rejected_prompts, reject_reason, should_notify) = if state.cleared {
            shared.declarations.lock().remove(session_id);
            (
                Status::Crashed,
                Some(CLEARED_CANCEL_DETAIL.to_owned()),
                withdraw_prompts(),
                CLEARED_CANCEL_DETAIL,
                false,
            )
        } else if state.binding_matches
            && state.mcp_current
            && let Some(worker) = state.latest_kept.as_ref()
        {
            if let Some(decl) = state.restored_declaration {
                shared
                    .declarations
                    .lock()
                    .insert(session_id.to_owned(), decl);
            }
            shared
                .snapshot_admission
                .rejected_epochs
                .lock()
                .remove(&(session_id.to_owned(), worker.worker_epoch.clone()));
            startups.remove(session_id);
            (
                super::worker_status(worker.state),
                None,
                Vec::new(),
                CANCEL_REASON,
                true,
            )
        } else if state.binding_matches
            && let Some(worker) = state.latest_kept.as_ref()
        {
            shared.declarations.lock().remove(session_id);
            let (status, detail) = if worker.state == WorkerState::Busy {
                (Status::Busy, None)
            } else {
                (Status::Crashed, Some(STALE_MCP_CANCEL_DETAIL.to_owned()))
            };
            (status, detail, withdraw_prompts(), CANCEL_REASON, false)
        } else {
            shared.declarations.lock().remove(session_id);
            let detail = state
                .latest_kept
                .is_some()
                .then(|| MISMATCH_CANCEL_DETAIL.to_owned());
            let reason = if detail.is_some() {
                MISMATCH_CANCEL_DETAIL
            } else {
                CANCEL_REASON
            };
            (Status::Crashed, detail, withdraw_prompts(), reason, false)
        };
        (
            status_rev,
            status,
            detail,
            rejected_prompts,
            reject_reason,
            should_notify,
        )
    };
    if !cancellation_owner_still_active(shared, session_id, cancel_gen) {
        return CancelOutcome::Superseded;
    }
    for command in rejected_prompts {
        super::notice_recovery::requeue_rejected_command(
            shared,
            session_id,
            Some(command),
            Some(reject_reason.to_owned()),
        );
    }
    if should_notify {
        let _ = shared.notify.send(());
    }
    tracing::warn!(session = %session_id, ?status, "reset declaration denied; reset cancelled");
    let applied = cancellation_owner_still_active(shared, session_id, cancel_gen)
        && shared
            .hub
            .set_status_if_revision(session_id, status_rev, status, detail);
    {
        let mut active_owners = shared.active_reset_owners.lock();
        if active_owners.get(session_id) == Some(&cancel_gen) {
            active_owners.remove(session_id);
        }
    }
    if applied || status_rev.is_none() {
        CancelOutcome::Cancelled
    } else {
        CancelOutcome::Superseded
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::{Frame, Hub, RemoteRuntime, read_frame, send_pending};
    use super::*;

    async fn wire(runtime: &RemoteRuntime) -> Vec<CoreCommand> {
        let mut bytes = Vec::new();
        Box::pin(send_pending(&runtime.shared, &mut bytes))
            .await
            .unwrap();
        let mut input = bytes.as_slice();
        let mut commands = Vec::new();
        while let Some(Frame::CoreCommand { command }) = read_frame(&mut input).await.unwrap() {
            commands.push(command);
        }
        commands
    }

    #[tokio::test]
    async fn a_reset_declaration_and_its_stop_wait_together_for_the_launch_plan() {
        let hub = Hub::new();
        hub.create_local_session(
            "s".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let bindings = format!(
            "{}s",
            crate::core::settings_keys::SESSION_MCP_BINDINGS_PREFIX
        );
        // A bound session whose launch plan is not prepared yet.
        hub.set_setting(bindings.clone(), serde_json::json!({"bindings": ["x"]}));
        let worker = super::super::tests::snapshot("s");
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        let mut update = worker.launch.clone().unwrap();
        update.provider_version = "2".to_owned();
        runtime.reset(update);
        // Neither the declaration nor the stop leaves, and neither is refused:
        // the old worker keeps running instead of relaunching its old release.
        let early = wire(&runtime).await;
        assert!(early.is_empty(), "{early:?}");
        let reset = |command: &CoreCommand| match command {
            CoreCommand::EnsureSession { session } => session.adopt_only,
            CoreCommand::StopSession { command_id, .. } => command_id.starts_with("reset-"),
            _ => false,
        };
        assert_eq!(
            runtime
                .pending_for_test()
                .iter()
                .filter(|c| reset(c))
                .count(),
            2
        );
        // Once the plan is current, the declaration leaves first and the stop
        // waits for Machine's explicit correlated Ensure acceptance ACK (R3-M17).
        hub.set_setting(bindings, serde_json::Value::Null);
        let pass1: Vec<_> = wire(&runtime).await.into_iter().filter(reset).collect();
        assert!(
            matches!(
                pass1.as_slice(),
                [CoreCommand::EnsureSession { session }] if session.adopt_only
            ),
            "{pass1:?}"
        );
        handle_ensure_command_ack(&runtime.shared, "s", None, true, None).await;
        let pass2: Vec<_> = wire(&runtime).await.into_iter().filter(reset).collect();
        assert!(
            matches!(
                pass2.as_slice(),
                [CoreCommand::StopSession { command_id, .. }] if command_id.starts_with("reset-")
            ),
            "{pass2:?}"
        );
        assert!(WAITING.lock().get("s").is_none());
    }

    fn bound_session(hub: &Hub, id: &str) -> String {
        hub.create_local_session(
            id.to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let bindings = format!(
            "{}{id}",
            crate::core::settings_keys::SESSION_MCP_BINDINGS_PREFIX
        );
        hub.set_setting(bindings.clone(), serde_json::json!({"bindings": ["x"]}));
        bindings
    }

    fn reset_stop(command: &CoreCommand) -> bool {
        matches!(command, CoreCommand::StopSession { command_id, .. } if command_id.starts_with("reset-"))
    }

    #[tokio::test]
    async fn a_same_release_reload_waits_for_its_launch_plan() {
        // The plan owner was bound to the worker being reset, so a reload's
        // declaration resolves no plan until a fresh owner is prepared. Its
        // stop must wait instead of relaunching from the Machine's cache
        // (2026-11-20, sess-1795152728753).
        let hub = Hub::new();
        let bindings = bound_session(&hub, "same-release");
        let worker = super::super::tests::snapshot("same-release");
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        runtime.reset(worker.launch.clone().unwrap());
        let early = wire(&runtime).await;
        assert!(early.is_empty(), "{early:?}");
        assert!(runtime.pending_for_test().iter().any(reset_stop));
        hub.set_setting(bindings, serde_json::Value::Null);
        let pass1 = wire(&runtime).await;
        assert!(
            pass1.iter().any(|c| matches!(
                c,
                CoreCommand::EnsureSession { session }
                    if session.session_id == "same-release" && session.adopt_only
            )),
            "{pass1:?}"
        );
        assert!(
            !pass1.iter().any(reset_stop),
            "stop must wait for explicit Ensure acceptance ACK: {pass1:?}"
        );
        handle_ensure_command_ack(&runtime.shared, "same-release", None, true, None).await;
        let commands = wire(&runtime).await;
        assert!(commands.iter().any(reset_stop), "{commands:?}");
        assert!(WAITING.lock().get("same-release").is_none());
    }

    #[tokio::test]
    async fn a_denied_reset_declaration_cancels_its_stop_and_keeps_the_worker() {
        let hub = Hub::new();
        bound_session(&hub, "denied");
        let worker = super::super::tests::snapshot("denied");
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        runtime.reset(worker.launch.clone().unwrap());
        // The plan wait is exhausted: the declaration meets admission, which
        // denies it because no current plan exists.
        let expired = std::time::Instant::now()
            .checked_sub(PLAN_WAIT + Duration::from_secs(1))
            .unwrap();
        WAITING.lock().insert("denied".to_owned(), expired);
        let commands = wire(&runtime).await;
        assert!(!commands.iter().any(reset_stop), "{commands:?}");
        assert!(!runtime.pending_for_test().iter().any(reset_stop));
        assert!(!runtime.shared.resetting.lock().contains("denied"));
        assert!(runtime.shared.workers.lock().contains_key("denied"));
        assert_eq!(hub.status("denied"), Some(super::super::Status::Busy));
        assert!(WAITING.lock().get("denied").is_none());
    }

    #[tokio::test]
    async fn a_cancelled_clear_fails_closed_and_keeps_the_old_context_fenced() {
        let hub = Hub::new();
        bound_session(&hub, "kept");
        let worker = super::super::tests::snapshot("kept");
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        assert!(super::super::apply_snapshot(&runtime.shared, &worker));
        hub.prepare_context_reset("kept");
        runtime.reset(worker.launch.clone().unwrap());
        let expired = std::time::Instant::now()
            .checked_sub(PLAN_WAIT + Duration::from_secs(1))
            .unwrap();
        WAITING.lock().insert("kept".to_owned(), expired);
        let commands = wire(&runtime).await;
        assert!(!commands.iter().any(reset_stop), "{commands:?}");
        // No fresh agent yet: the session needs a restart instead of
        // silently running the cleared context.
        assert_eq!(hub.status("kept"), Some(super::super::Status::Crashed));
        super::super::handle_frame(
            &runtime.shared,
            Frame::WorkerEvent {
                agent_no: None,
                session_id: "kept".into(),
                worker_epoch: worker.worker_epoch.clone(),
                runtime_seq: 5,
                event: super::super::RuntimeEvent::ContextUsage {
                    used: 7,
                    size: 10,
                    raw: serde_json::Value::Null,
                    observed_at_ms: 1,
                },
                diagnostics: Vec::new(),
            },
            &mut tokio::io::sink(),
        )
        .await
        .unwrap();
        let meta = hub.session_info("kept").unwrap().meta;
        assert_eq!(meta.context_used, 0);
        assert_eq!(meta.agent_session_id, None);
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn stale_reset_declaration_cannot_overwrite_newer_pending_version() {
        let hub = Hub::new();
        hub.create_local_session(
            "superseded".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let worker = super::super::tests::snapshot("superseded");
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();

        let mut stale = worker.launch.clone().unwrap();
        stale.adopt_only = true;
        stale.cwd = "/tmp/old-cwd".to_owned();
        stale.mcp_plan = Some(Box::new(crate::mcp_binding::NativeLaunchPlan {
            schema: 1,
            command: "/bin/stale-plan".to_owned(),
            bindings: Vec::new(),
        }));
        runtime.reset(stale.clone());

        let key = "ensure:superseded";
        let v1 = runtime
            .shared
            .pending
            .lock()
            .version(key)
            .expect("initial ensure version");

        // Interleave a newer reset declaration (version v2) with a different cwd.
        let mut newer = worker.launch.clone().unwrap();
        newer.adopt_only = true;
        newer.cwd = "/tmp/new-cwd".to_owned();
        newer.mcp_plan = Some(Box::new(crate::mcp_binding::NativeLaunchPlan {
            schema: 1,
            command: "/bin/newer-plan".to_owned(),
            bindings: Vec::new(),
        }));
        runtime
            .shared
            .declarations
            .lock()
            .insert("superseded".to_owned(), newer.clone());
        let v2 = runtime.shared.pending.lock().insert(
            key.to_owned(),
            CoreCommand::EnsureSession {
                session: newer.clone(),
            },
        );
        assert!(v2 > v1);

        // Passing the stale v1 snapshot into `current()` must be skipped and
        // must NOT overwrite either `pending` (at v2) or `declarations`.
        let mut deferred = HashSet::new();
        assert!(
            !runtime.shared.pending.lock().update_if_version(
                key,
                v1,
                CoreCommand::EnsureSession {
                    session: stale.clone(),
                },
            ),
            "update_if_version must refuse stale version v1 once v2 is installed"
        );
        assert!(
            current(
                &runtime.shared,
                key,
                v1,
                CoreCommand::EnsureSession { session: stale },
                &mut deferred,
            )
            .is_none(),
            "stale snapshot must be skipped once a newer version exists"
        );
        assert!(
            deferred.contains("superseded"),
            "skipping a stale reset declaration must defer the session for this pass"
        );
        // Any reset stop ordered behind the skipped declaration in the same pass
        // must also wait rather than going out ahead of v2's EnsureSession.
        assert!(
            current(
                &runtime.shared,
                "reset-1",
                1,
                CoreCommand::StopSession {
                    session_id: "superseded".to_owned(),
                    command_id: "reset-1".to_owned(),
                },
                &mut deferred,
            )
            .is_none(),
            "reset stop must wait in the same pass when its stale declaration was skipped"
        );
        assert_eq!(runtime.shared.pending.lock().version(key), Some(v2));
        match runtime.shared.pending.lock().get(key) {
            Some(CoreCommand::EnsureSession { session }) => {
                assert_eq!(session.cwd, "/tmp/new-cwd");
                assert_eq!(
                    session.mcp_plan.as_ref().map(|p| p.command.as_str()),
                    Some("/bin/newer-plan")
                );
            }
            other => panic!("expected newer EnsureSession in pending, got {other:?}"),
        }
        assert_eq!(
            runtime
                .shared
                .declarations
                .lock()
                .get("superseded")
                .and_then(|d| d.mcp_plan.as_ref())
                .map(|p| p.command.as_str()),
            Some("/bin/newer-plan")
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn a_denied_named_cross_release_reload_rolls_back_pin_declarations_and_config_startup() {
        let (sink, mut store_rx) = crate::core::StoreSink::channel(
            32,
            std::sync::Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub = Hub::with_store(Some(sink));
        let account: crate::provider_account::ProviderAccountId =
            "354e04a2-2a48-8d7c-b153-a5d18aa6725c".parse().unwrap();
        let old_behavior = crate::provider::legacy_behavior("codex");
        let new_behavior = crate::provider::legacy_behavior("claude-code");
        let initial_meta: crate::model::SessionMeta = serde_json::from_value(serde_json::json!({
            "id": "named-reload",
            "provider": "codex",
            "machine_id": "hawk",
            "workspace_id": "project",
            "cwd": "/tmp",
            "title": "named-reload",
            "status": "running",
            "owner_user_id": "owner-1",
            "provider_account_id": account,
            "provider_auth_generation": 2,
            "provider_version": "3.6.56",
            "provider_generation_digest": "sha256:old",
            "agent_session_id": "native-thread-1"
        }))
        .unwrap();
        let mut initial_meta = initial_meta;
        initial_meta.provider_behavior = Some(old_behavior.clone());
        hub.project_persisted_session(initial_meta.clone());
        hub.push(
            "named-reload",
            crate::core::Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"text": "hello"}
                }),
            },
        );
        hub.set_background_tasks("named-reload", 0);
        let before = hub.session_info("named-reload").unwrap().meta;

        let mut worker = super::super::tests::snapshot("named-reload");
        worker.state = super::super::WorkerState::Running;
        worker.agent_session_id = Some("native-thread-1".into());
        let kept_launch = worker.launch.as_mut().unwrap();
        kept_launch.provider = "codex".into();
        kept_launch.provider_account_id = account.clone();
        kept_launch.provider_auth_generation = Some(2);
        kept_launch.provider_version = "3.6.56".into();
        kept_launch.provider_generation_digest = "sha256:old".into();
        kept_launch.provider_behavior = Some(old_behavior.clone());
        kept_launch.cwd = "/tmp".into();

        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();

        let carry = crate::core::NamedReleaseCarry {
            session_id: "named-reload".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &new_behavior,
            true,
            Some(&carry),
        )
        .unwrap();
        let mut update_launch = worker.launch.clone().unwrap();
        update_launch.provider_version = "3.6.58".into();
        update_launch.provider_generation_digest = "sha256:new".into();
        update_launch.provider_behavior = Some(new_behavior);
        runtime.reset(update_launch);

        // Simulate a stale rejected epoch recorded during the 3.6.58 mismatch window.
        runtime
            .shared
            .snapshot_admission
            .rejected_epochs
            .lock()
            .insert(("named-reload".into(), worker.worker_epoch.clone()));

        // Spawn a FIFO store-writer task that records writes in arrival order
        // and acknowledges `StoreWrite::RollbackProvider`.
        let acks = hub.store_ack_sink();
        let writer_task = tokio::spawn(async move {
            let mut ops = Vec::new();
            while let Some(write) = store_rx.recv().await {
                match write {
                    crate::core::StoreWrite::PutSetting { key, value }
                        if key.starts_with(
                            crate::core::settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
                        ) =>
                    {
                        ops.push(if value.is_null() {
                            "clear_rollback".to_owned()
                        } else {
                            "persist_rollback".to_owned()
                        });
                    }
                    crate::core::StoreWrite::ReloadProvider(meta) => {
                        ops.push(format!("reload:{}", meta.provider_version));
                    }
                    crate::core::StoreWrite::ReloadProviderWithRollback {
                        meta, ack_id, ..
                    } => {
                        ops.push(format!("reload_with_rollback:{}", meta.provider_version));
                        if let Some(id) = ack_id {
                            acks.complete(id, Ok(true));
                        }
                    }
                    crate::core::StoreWrite::RollbackProvider {
                        meta,
                        expected_target_version,
                        expected_target_digest,
                        ack_id,
                    } => {
                        ops.push(format!(
                            "rollback:{}<-{}@{}",
                            meta.provider_version, expected_target_version, expected_target_digest
                        ));
                        if let Some(id) = ack_id {
                            acks.complete(id, Ok(true));
                        }
                    }
                    _ => {}
                }
            }
            ops
        });

        // No native_store is configured on this test runtime, so admission denies
        // the named-account reset declaration before its stop leaves.
        let commands = wire(&runtime).await;
        assert!(!commands.iter().any(reset_stop), "{commands:?}");
        assert!(!runtime.pending_for_test().iter().any(reset_stop));

        let after = hub.session_info("named-reload").unwrap().meta;
        assert_eq!(after.status, Status::Running);
        assert_eq!(after.provider_version, "3.6.56");
        assert_eq!(after.provider_generation_digest, "sha256:old");
        assert_eq!(after.provider_behavior, Some(old_behavior));
        assert!(after.provider_update.is_none());
        assert!(hub.automatic_update_failed_within(
            "hawk",
            "codex",
            "sha256:new",
            Duration::from_secs(60),
        ));
        assert_eq!(
            runtime
                .shared
                .declarations
                .lock()
                .get("named-reload")
                .map(|d| (
                    d.provider_version.as_str(),
                    d.provider_generation_digest.as_str()
                )),
            Some(("3.6.56", "sha256:old"))
        );
        assert!(
            !runtime
                .shared
                .config_startups
                .lock()
                .contains("named-reload")
        );
        assert!(
            !runtime
                .shared
                .snapshot_admission
                .rejected_epochs
                .lock()
                .contains(&("named-reload".into(), worker.worker_epoch))
        );

        drop(runtime);
        drop(hub);
        let ops = writer_task.await.unwrap();
        assert_eq!(
            ops,
            vec![
                "reload_with_rollback:3.6.58",
                "rollback:3.6.56<-3.6.58@sha256:new",
                "clear_rollback",
            ]
        );
    }

    #[tokio::test]
    async fn a_denied_cross_release_reload_without_matching_worker_fails_closed() {
        let hub = Hub::new();
        let account: crate::provider_account::ProviderAccountId =
            "354e04a2-2a48-8d7c-b153-a5d18aa6725c".parse().unwrap();
        let behavior = crate::provider::legacy_behavior("codex");
        let mut initial_meta: crate::model::SessionMeta =
            serde_json::from_value(serde_json::json!({
                "id": "named-mismatch",
                "provider": "codex",
                "machine_id": "hawk",
                "workspace_id": "project",
                "cwd": "/tmp",
                "title": "named-mismatch",
                "status": "running",
                "owner_user_id": "owner-1",
                "provider_account_id": account,
                "provider_auth_generation": 2,
                "provider_version": "3.6.56",
                "provider_generation_digest": "sha256:old",
                "agent_session_id": "native-thread-2"
            }))
            .unwrap();
        initial_meta.provider_behavior = Some(behavior.clone());
        hub.project_persisted_session(initial_meta);
        hub.push(
            "named-mismatch",
            crate::core::Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"text": "hello"}
                }),
            },
        );
        let before = hub.session_info("named-mismatch").unwrap().meta;

        // Cached worker has an unexpected older release that does NOT match rollback.
        let mut worker = super::super::tests::snapshot("named-mismatch");
        worker.state = super::super::WorkerState::Running;
        let kept_launch = worker.launch.as_mut().unwrap();
        kept_launch.provider = "codex".into();
        kept_launch.provider_account_id = account.clone();
        kept_launch.provider_auth_generation = Some(2);
        kept_launch.provider_version = "3.6.55".into();
        kept_launch.provider_generation_digest = "sha256:other".into();
        kept_launch.cwd = "/tmp".into();
        let mut update_launch = kept_launch.clone();
        update_launch.provider_version = "3.6.58".into();
        update_launch.provider_generation_digest = "sha256:new".into();

        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker]);
        runtime.connect_for_test();
        let carry = crate::core::NamedReleaseCarry {
            session_id: "named-mismatch".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        runtime.reset(update_launch);

        let commands = wire(&runtime).await;
        assert!(!commands.iter().any(reset_stop), "{commands:?}");
        assert_eq!(hub.status("named-mismatch"), Some(Status::Crashed));
        assert!(
            !runtime
                .shared
                .declarations
                .lock()
                .contains_key("named-mismatch")
        );
        assert!(
            !runtime
                .shared
                .config_startups
                .lock()
                .contains("named-mismatch")
        );
    }

    pub(crate) fn named_reload_fixture(
        id: &str,
        store_sink: Option<crate::core::StoreSink>,
    ) -> (
        Hub,
        std::sync::Arc<RemoteRuntime>,
        WorkerSnapshot,
        crate::model::SessionMeta,
        cowboy_provider_sdk::ProviderBehaviorContract,
    ) {
        let hub = Hub::with_store(store_sink);
        let account: crate::provider_account::ProviderAccountId =
            "354e04a2-2a48-8d7c-b153-a5d18aa6725c".parse().unwrap();
        let old_behavior = crate::provider::legacy_behavior("codex");
        let mut initial_meta: crate::model::SessionMeta =
            serde_json::from_value(serde_json::json!({
                "id": id,
                "provider": "codex",
                "machine_id": "hawk",
                "workspace_id": "project",
                "cwd": "/tmp",
                "title": id,
                "status": "running",
                "owner_user_id": "owner-1",
                "provider_account_id": account,
                "provider_auth_generation": 2,
                "provider_version": "3.6.56",
                "provider_generation_digest": "sha256:old",
                "agent_session_id": "native-thread-1"
            }))
            .unwrap();
        initial_meta.provider_behavior = Some(old_behavior.clone());
        hub.project_persisted_session(initial_meta);
        hub.push(
            id,
            crate::core::Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"text": "hello"}
                }),
            },
        );
        let before = hub.session_info(id).unwrap().meta;

        let mut worker = super::super::tests::snapshot(id);
        worker.state = WorkerState::Running;
        worker.agent_session_id = Some("native-thread-1".into());
        let kept_launch = worker.launch.as_mut().unwrap();
        kept_launch.provider = "codex".into();
        kept_launch.provider_account_id = account;
        kept_launch.provider_auth_generation = Some(2);
        kept_launch.provider_version = "3.6.56".into();
        kept_launch.provider_generation_digest = "sha256:old".into();
        kept_launch.provider_behavior = Some(old_behavior.clone());
        kept_launch.cwd = "/tmp".into();

        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        (hub, runtime, worker, before, old_behavior)
    }

    #[tokio::test]
    async fn cancelled_clear_and_mismatched_reload_requeue_held_prompts_before_reopening() {
        // F2: held prompt queued behind a Clear that fails admission MUST be
        // returned to Hub queue rather than sent to the cleared old worker.
        let hub = Hub::new();
        bound_session(&hub, "clear-prompt");
        let worker = super::super::tests::snapshot("clear-prompt");
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        assert!(super::super::apply_snapshot(&runtime.shared, &worker));
        hub.prepare_context_reset("clear-prompt");
        runtime.reset(worker.launch.clone().unwrap());
        runtime.shared.pending.lock().insert(
            "prompt-held-clear".into(),
            CoreCommand::Prompt {
                session_id: "clear-prompt".into(),
                command_id: "prompt-held-clear".into(),
                turn_id: "turn-held-1".into(),
                content: vec![serde_json::json!({"type": "text", "text": "after clear"})],
                cmid: Some("cmid-held-clear".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        let expired = std::time::Instant::now()
            .checked_sub(PLAN_WAIT + Duration::from_secs(1))
            .unwrap();
        WAITING.lock().insert("clear-prompt".to_owned(), expired);

        let commands = wire(&runtime).await;
        assert!(
            !commands
                .iter()
                .any(|c| matches!(c, CoreCommand::Prompt { .. })),
            "held prompt must NOT be sent to cleared old worker: {commands:?}"
        );
        assert!(
            !runtime
                .shared
                .pending
                .lock()
                .contains_key("prompt-held-clear"),
            "held prompt must be removed from pending by fail_config_startup"
        );
        assert_eq!(hub.status("clear-prompt"), Some(Status::Crashed));
        assert!(
            hub.has_queued_cmid("clear-prompt", "cmid-held-clear"),
            "held prompt must be returned to Hub queue"
        );
    }

    #[tokio::test]
    async fn skipped_reset_declaration_defers_its_stop_in_the_same_pass() {
        // F3 (Controller): if EnsureSession(adopt_only) returns Skipped in
        // send_pending (e.g. fenced before write), its StopSession("reset-...")
        // must NOT leave in the same pass.
        let hub = Hub::new();
        hub.create_local_session(
            "skip-defer".to_owned(),
            "codex".to_owned(),
            "/tmp".to_owned(),
            "test".to_owned(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let worker = super::super::tests::snapshot("skip-defer");
        let runtime = RemoteRuntime::for_test(hub, vec![worker.clone()]);
        runtime.connect_for_test();
        runtime.reset(worker.launch.unwrap());
        runtime
            .shared
            .fenced_commands
            .lock()
            .insert("ensure:skip-defer".into());

        // Clear the fence after the snapshot is taken inside send_pending? Even
        // simpler: simulate Skipped via shutdown=false + pending version check
        // by fencing ensure:skip-defer only during send: here fenced_commands
        // skips ensure at line 1915, so instead test when native_admission::send
        // itself returns Skipped by removing ensure right before write or
        // shutting down. Directly verify shutdown makes send return Skipped
        // and defers the stop.
        runtime
            .shared
            .fenced_commands
            .lock()
            .remove("ensure:skip-defer");
        runtime
            .shared
            .shutdown
            .store(true, std::sync::atomic::Ordering::Release);
        let commands = wire(&runtime).await;
        assert!(
            !commands.iter().any(reset_stop),
            "reset stop must never leave when its declaration was skipped: {commands:?}"
        );
    }

    #[tokio::test]
    async fn attempted_reset_stop_after_reconnect_never_rolls_back_hub() {
        // F4: if the reset stop is in `attempted_sends` (surviving reconnect
        // after `sent` was cleared), a denied replay of `ensure:<id>` must NOT
        // withdraw the stop or roll back Hub over a possibly completed reset.
        let (hub, runtime, worker, before, old_behavior) =
            named_reload_fixture("attempted-stop", None);
        let carry = crate::core::NamedReleaseCarry {
            session_id: "attempted-stop".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        let mut update_launch = worker.launch.clone().unwrap();
        update_launch.provider_version = "3.6.58".into();
        update_launch.provider_generation_digest = "sha256:new".into();
        runtime.reset(update_launch);

        let stop_id = runtime
            .shared
            .active_reset_commands
            .lock()
            .get("attempted-stop")
            .cloned()
            .expect("active reset stop");
        // Reconnect cleared `sent`, but `attempted_sends` retains the stop.
        runtime.shared.sent.lock().clear();
        runtime
            .shared
            .attempted_sends
            .lock()
            .insert(stop_id.clone());

        let _commands = wire(&runtime).await;
        // Stop was NOT withdrawn and Hub was NOT rolled back to 3.6.56!
        assert!(
            runtime.shared.pending.lock().contains_key(&stop_id),
            "already-attempted reset stop must not be withdrawn"
        );
        assert!(runtime.shared.resetting.lock().contains("attempted-stop"));
        assert_eq!(
            hub.session_info("attempted-stop")
                .unwrap()
                .meta
                .provider_version,
            "3.6.58"
        );
    }

    #[tokio::test]
    async fn rollback_rejects_placeholder_different_native_thread_system_and_behavior_mismatch() {
        // F5: rollback must reject broker- placeholders, different native IDs,
        // mismatched `system` flag, and mismatched `provider_behavior`.
        enum BadCase {
            Placeholder,
            DifferentThread,
            SystemMismatch,
            BehaviorMismatch,
        }
        for (idx, case) in [
            BadCase::Placeholder,
            BadCase::DifferentThread,
            BadCase::SystemMismatch,
            BadCase::BehaviorMismatch,
        ]
        .into_iter()
        .enumerate()
        {
            let id = format!("f5-case-{idx}");
            let (hub, runtime, mut worker, before, old_behavior) = named_reload_fixture(&id, None);
            match case {
                BadCase::Placeholder => worker.worker_epoch = format!("broker-{id}"),
                BadCase::DifferentThread => worker.agent_session_id = Some("other-thread".into()),
                BadCase::SystemMismatch => worker.launch.as_mut().unwrap().system = true,
                BadCase::BehaviorMismatch => {
                    worker.launch.as_mut().unwrap().provider_behavior =
                        Some(crate::provider::legacy_behavior("claude-code"));
                }
            }
            runtime
                .shared
                .workers
                .lock()
                .insert(id.clone(), worker.clone());

            let carry = crate::core::NamedReleaseCarry {
                session_id: id.clone(),
                auth_generation: 2,
                version: "3.6.58".into(),
                digest: "sha256:new".into(),
            };
            hub.begin_provider_reload(
                &before,
                "3.6.58",
                "sha256:new",
                &old_behavior,
                false,
                Some(&carry),
            )
            .unwrap();
            let mut update = worker.launch.clone().unwrap();
            update.provider_version = "3.6.58".into();
            update.provider_generation_digest = "sha256:new".into();
            runtime.reset(update);

            let _ = wire(&runtime).await;
            let meta = hub.session_info(&id).unwrap().meta;
            assert_eq!(
                meta.provider_version, "3.6.58",
                "case {idx}: invalid surviving worker must NOT trigger rollback"
            );
            assert_eq!(meta.status, Status::Crashed, "case {idx}: must fail closed");
        }
    }

    #[tokio::test]
    async fn rollback_fails_closed_when_store_rejects_or_target_mismatch_occurs() {
        // F6: when the store channel is closed (StoreRejected) OR when the
        // store writer acknowledges Ok(false) (row moved off target), Hub must
        // NOT roll back to 3.6.56 and must fail closed without sending prompts.
        for store_closed in [true, false] {
            let id = if store_closed {
                "f6-store-closed"
            } else {
                "f6-target-mismatch"
            };
            let (sink, mut store_rx) = crate::core::StoreSink::channel(
                16,
                std::sync::Arc::new(crate::core::PersistenceHealth::default()),
            );
            let (hub, runtime, worker, before, old_behavior) = named_reload_fixture(id, Some(sink));
            let carry = crate::core::NamedReleaseCarry {
                session_id: id.into(),
                auth_generation: 2,
                version: "3.6.58".into(),
                digest: "sha256:new".into(),
            };
            hub.begin_provider_reload(
                &before,
                "3.6.58",
                "sha256:new",
                &old_behavior,
                false,
                Some(&carry),
            )
            .unwrap();
            let mut update = worker.launch.clone().unwrap();
            update.provider_version = "3.6.58".into();
            update.provider_generation_digest = "sha256:new".into();
            runtime.reset(update);
            runtime.shared.pending.lock().insert(
                format!("prompt-{id}"),
                CoreCommand::Prompt {
                    session_id: id.into(),
                    command_id: format!("prompt-{id}"),
                    turn_id: "turn-f6".into(),
                    content: vec![serde_json::json!({"type": "text", "text": "hold me"})],
                    cmid: Some(format!("cmid-{id}")),
                    trace: None,
                    echo_artifacts: false,
                    observe_subagents: false,
                    expected_worker_epoch: None,
                    acknowledged_uncertain_sequence: None,
                },
            );

            let acks = hub.store_ack_sink();
            let handle = Some(tokio::spawn(async move {
                while let Some(write) = store_rx.recv().await {
                    match write {
                        crate::core::StoreWrite::ReloadProviderWithRollback {
                            ack_id: Some(ack_id),
                            ..
                        } => {
                            acks.complete(ack_id, Ok(true));
                            if store_closed {
                                // Simulate persistence channel closing after
                                // target commit and before rollback enqueue.
                                drop(store_rx);
                                break;
                            }
                        }
                        crate::core::StoreWrite::RollbackProvider {
                            ack_id: Some(ack_id),
                            ..
                        } => {
                            acks.complete(ack_id, Ok(false));
                        }
                        _ => {}
                    }
                }
            }));

            let commands = wire(&runtime).await;
            assert!(
                !commands
                    .iter()
                    .any(|c| matches!(c, CoreCommand::Prompt { .. }))
            );
            let meta = hub.session_info(id).unwrap().meta;
            assert_eq!(
                meta.provider_version, "3.6.58",
                "Hub must not roll back when SQL did not confirm rollback"
            );
            assert_eq!(meta.status, Status::Crashed);
            assert!(
                hub.has_queued_cmid(id, &format!("cmid-{id}")),
                "held prompt returned to queue"
            );

            drop(runtime);
            drop(hub);
            if let Some(handle) = handle {
                handle.await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn default_account_mismatch_and_idle_stale_mcp_plan_fail_closed_without_sending_prompts()
    {
        // F8 part 1: default account without execution_binding whose worker
        // release mismatches Hub must NOT be reported running or keep its declaration.
        let hub = Hub::new();
        bound_session(&hub, "def-mismatch");
        let mut worker = super::super::tests::snapshot("def-mismatch");
        worker.state = WorkerState::Running;
        worker.launch.as_mut().unwrap().provider_version = "1.0.0".into();
        worker.launch.as_mut().unwrap().provider_generation_digest = "sha256:v1".into();
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        let mut update = worker.launch.clone().unwrap();
        update.provider_version = "2.0.0".into();
        update.provider_generation_digest = "sha256:v2".into();
        runtime.reset(update);
        let expired = std::time::Instant::now()
            .checked_sub(PLAN_WAIT + Duration::from_secs(1))
            .unwrap();
        WAITING.lock().insert("def-mismatch".to_owned(), expired);

        let _ = wire(&runtime).await;
        assert_eq!(hub.status("def-mismatch"), Some(Status::Crashed));
        assert!(
            !runtime
                .shared
                .declarations
                .lock()
                .contains_key("def-mismatch")
        );

        // F8 part 2: idle (`Running`) worker whose MCP launch policy is not
        // current must fail closed and requeue waiting prompts instead of
        // releasing them to the stale plan.
        let hub2 = Hub::new();
        bound_session(&hub2, "stale-mcp-idle");
        let mut idle_worker = super::super::tests::snapshot("stale-mcp-idle");
        idle_worker.state = WorkerState::Running;
        let runtime2 = RemoteRuntime::for_test(hub2.clone(), vec![idle_worker.clone()]);
        runtime2.connect_for_test();
        runtime2.reset(idle_worker.launch.unwrap());
        runtime2.shared.pending.lock().insert(
            "prompt-stale-mcp".into(),
            CoreCommand::Prompt {
                session_id: "stale-mcp-idle".into(),
                command_id: "prompt-stale-mcp".into(),
                turn_id: "turn-stale".into(),
                content: vec![serde_json::json!({"type": "text", "text": "needs new mcp"})],
                cmid: Some("cmid-stale-mcp".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );
        WAITING.lock().insert("stale-mcp-idle".to_owned(), expired);

        let commands2 = wire(&runtime2).await;
        assert!(
            !commands2
                .iter()
                .any(|c| matches!(c, CoreCommand::Prompt { .. })),
            "waiting prompt must NOT be sent to idle worker with stale MCP plan"
        );
        assert_eq!(hub2.status("stale-mcp-idle"), Some(Status::Crashed));
        assert!(
            !runtime2
                .shared
                .declarations
                .lock()
                .contains_key("stale-mcp-idle")
        );
        assert!(hub2.has_queued_cmid("stale-mcp-idle", "cmid-stale-mcp"));
    }

    #[tokio::test]
    async fn stale_denied_version_cannot_cancel_newer_reset_or_remove_its_declaration() {
        // F9: an older denied (key, version) must not withdraw a newer reset's
        // stop, consume its rollback, or delete its newer `ensure:<id>`.
        let (hub, runtime, worker, before, old_behavior) =
            named_reload_fixture("stale-deny-f9", None);
        let carry = crate::core::NamedReleaseCarry {
            session_id: "stale-deny-f9".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        let mut stale_launch = worker.launch.clone().unwrap();
        stale_launch.provider_version = "3.6.57".into();
        stale_launch.provider_generation_digest = "sha256:stale".into();
        runtime.reset(stale_launch.clone());
        let stale_version = runtime
            .shared
            .pending
            .lock()
            .version("ensure:stale-deny-f9")
            .unwrap();

        // A newer reset replaces `ensure:stale-deny-f9` and installs a new stop.
        let mut newer_launch = worker.launch.clone().unwrap();
        newer_launch.provider_version = "3.6.58".into();
        newer_launch.provider_generation_digest = "sha256:new".into();
        runtime.reset(newer_launch.clone());
        let newer_stop = runtime
            .shared
            .active_reset_commands
            .lock()
            .get("stale-deny-f9")
            .cloned()
            .unwrap();

        stale_launch.adopt_only = true;
        denied(
            &runtime.shared,
            "ensure:stale-deny-f9".into(),
            stale_version,
            &CoreCommand::EnsureSession {
                session: stale_launch,
            },
        )
        .await
        .unwrap();

        assert!(
            runtime
                .shared
                .pending
                .lock()
                .contains_key("ensure:stale-deny-f9"),
            "newer ensure declaration must remain untouched"
        );
        assert!(
            runtime.shared.pending.lock().contains_key(&newer_stop),
            "newer reset stop must remain untouched"
        );
        assert_eq!(
            hub.session_info("stale-deny-f9")
                .unwrap()
                .meta
                .provider_version,
            "3.6.58"
        );
    }

    #[tokio::test]
    async fn a_denied_prompt_goes_back_only_when_it_was_never_written() {
        for provider in ["claude-code", "codex"] {
            for attempted in [false, true] {
                let hub = Hub::new();
                let (id, cwd) = ("denied-prompt", "/tmp".to_owned());
                hub.create_local_session(
                    id.into(),
                    provider.into(),
                    cwd,
                    id.into(),
                    crate::core::SessionOrigin::Api,
                    false,
                );
                hub.set_paused(id, true);
                let runtime = RemoteRuntime::for_test(hub.clone(), vec![]);
                let content = vec![serde_json::json!({"type": "text", "text": "do it"})];
                let key = runtime.prompt(id, content, Some("a".into()));
                if attempted {
                    let mut sends = runtime.shared.attempted_sends.lock();
                    sends.insert(key.clone());
                }
                let (command, version) = {
                    let pending = runtime.shared.pending.lock();
                    let command = pending.get(&key).cloned().unwrap();
                    (command, pending.version(&key).unwrap())
                };
                denied(&runtime.shared, key.clone(), version, &command)
                    .await
                    .unwrap();
                let (queue, drafts) = hub.queue_and_drafts(id, |_| true).unwrap();
                let texts = [queue, drafts].map(|rows| {
                    let texts = rows.into_iter().map(|row| row.text);
                    texts.collect::<Vec<_>>()
                });
                let expected = if attempted {
                    [vec![], vec!["do it".to_owned()]]
                } else {
                    [vec!["do it".to_owned()], vec![]]
                };
                assert_eq!(texts, expected, "{provider}, attempted {attempted}");
                assert!(!runtime.shared.pending.lock().contains_key(&key));
            }
        }
    }

    #[test]
    fn reconcile_provider_release_clears_abandoned_update_and_never_charges_surviving_digest() {
        // F11: when reconciliation restores the surviving release for a default
        // account, `provider_update` and the persisted rollback setting must be
        // cleared immediately so a subsequent Running settlement does not treat
        // the abandoned target as finished and cancellation never charges the
        // surviving digest as failed.
        let hub = Hub::new();
        let behavior = crate::provider::legacy_behavior("codex");
        let mut initial_meta: crate::model::SessionMeta =
            serde_json::from_value(serde_json::json!({
                "id": "reconcile-f11",
                "provider": "codex",
                "machine_id": "hawk",
                "workspace_id": "project",
                "cwd": "/tmp",
                "title": "reconcile-f11",
                "status": "running",
                "provider_version": "3.6.56",
                "provider_generation_digest": "sha256:surviving",
                "agent_session_id": "native-f11"
            }))
            .unwrap();
        initial_meta.provider_behavior = Some(behavior.clone());
        hub.project_persisted_session(initial_meta);
        hub.push(
            "reconcile-f11",
            crate::core::Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"text": "hi"}
                }),
            },
        );
        hub.set_background_tasks("reconcile-f11", 0);
        let before = hub.session_info("reconcile-f11").unwrap().meta;
        hub.begin_provider_reload(&before, "3.6.58", "sha256:target", &behavior, true, None)
            .unwrap();
        let rollback_key = format!(
            "{}reconcile-f11",
            crate::core::settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX
        );
        assert!(hub.setting(&rollback_key).is_some());

        let mut surviving = super::super::tests::snapshot("reconcile-f11");
        surviving.state = WorkerState::Running;
        surviving.agent_session_id = Some("native-f11".into());
        let launch = surviving.launch.as_mut().unwrap();
        launch.provider = "codex".into();
        launch.provider_version = "3.6.56".into();
        launch.provider_generation_digest = "sha256:surviving".into();
        launch.provider_behavior = Some(behavior);
        launch.cwd = "/tmp".into();

        hub.reconcile_provider_release(&surviving);
        let reconciled = hub.session_info("reconcile-f11").unwrap().meta;
        assert_eq!(reconciled.provider_version, "3.6.56");
        assert!(
            reconciled.provider_update.is_none(),
            "reconciliation must settle abandoned provider_update"
        );
        assert!(
            hub.setting(&rollback_key).is_none(),
            "reconciliation must clear persisted rollback setting"
        );

        // Even if a late cancellation now runs against the reconciled session,
        // it must NEVER charge automatic_update_failure to sha256:surviving.
        let _ = hub.prepare_provider_reload_rollback(
            "reconcile-f11",
            Some(&surviving),
            ("3.6.58", "sha256:target"),
            None,
            false,
            None,
        );
        assert!(
            !hub.automatic_update_failed_within(
                "hawk",
                "codex",
                "sha256:surviving",
                Duration::from_secs(60),
            ),
            "surviving release digest must never be charged as a failed update"
        );
    }

    #[tokio::test]
    async fn cancelling_reload_preserves_already_attempted_prompts_without_replay() {
        // R2-H3: cancelling a reload only requeues prompts proven unattempted
        // (`!sent && !attempted_sends`); an already-attempted prompt remains
        // pending for ACK/completion and is NOT replayed under a new command ID.
        let (hub, runtime, worker, before, old_behavior) =
            named_reload_fixture("r2-h3-prompt", None);
        let carry = crate::core::NamedReleaseCarry {
            session_id: "r2-h3-prompt".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        let mut update = worker.launch.clone().unwrap();
        update.provider_version = "3.6.58".into();
        update.provider_generation_digest = "sha256:new".into();
        runtime.reset(update);

        let make_prompt = |cid: &str, cmid: &str| CoreCommand::Prompt {
            session_id: "r2-h3-prompt".into(),
            command_id: cid.into(),
            turn_id: format!("turn-{cid}"),
            content: vec![serde_json::json!({"type": "text", "text": cid})],
            cmid: Some(cmid.into()),
            trace: None,
            echo_artifacts: false,
            observe_subagents: false,
            expected_worker_epoch: None,
            acknowledged_uncertain_sequence: None,
        };
        runtime.shared.pending.lock().insert(
            "prompt-attempted".into(),
            make_prompt("prompt-attempted", "cmid-att"),
        );
        runtime
            .shared
            .attempted_sends
            .lock()
            .insert("prompt-attempted".into());
        runtime.shared.pending.lock().insert(
            "prompt-fresh".into(),
            make_prompt("prompt-fresh", "cmid-fresh"),
        );

        // Force mismatch so cancellation calls prompt withdrawal instead of
        // releasing to the kept worker.
        runtime.shared.workers.lock().remove("r2-h3-prompt");
        let _ = wire(&runtime).await;

        assert!(
            runtime
                .shared
                .pending
                .lock()
                .contains_key("prompt-attempted"),
            "R2-H3: already-attempted prompt MUST remain pending for ACK/completion"
        );
        assert!(
            !hub.has_queued_cmid("r2-h3-prompt", "cmid-att"),
            "R2-H3: already-attempted prompt MUST NOT be requeued for replay"
        );
        assert!(
            !runtime.shared.pending.lock().contains_key("prompt-fresh"),
            "unattempted prompt should be withdrawn"
        );
        assert!(
            hub.has_queued_cmid("r2-h3-prompt", "cmid-fresh"),
            "unattempted prompt should be requeued"
        );
    }

    #[tokio::test]
    async fn superseded_reset_retires_older_stop_and_unpaired_stop_never_sends() {
        // R2-M1 + R2-H6: superseding a reset retires its older unattempted stop
        // immediately, fencing `ensure:<sid>` defers its paired stop, and a
        // denied replay after reconnect fences an attempted stop so it is never
        // emitted without its declaration.
        let (hub, runtime, worker, before, old_behavior) = named_reload_fixture("r2-h6-m1", None);
        let carry = crate::core::NamedReleaseCarry {
            session_id: "r2-h6-m1".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();

        let mut launch1 = worker.launch.clone().unwrap();
        launch1.provider_version = "3.6.57".into();
        launch1.provider_generation_digest = "sha256:first".into();
        runtime.reset(launch1);
        let stop1 = runtime
            .shared
            .active_reset_commands
            .lock()
            .get("r2-h6-m1")
            .cloned()
            .unwrap();
        assert!(runtime.shared.pending.lock().contains_key(&stop1));

        // Second reset supersedes first: stop1 MUST be retired immediately!
        let mut launch2 = worker.launch.clone().unwrap();
        launch2.provider_version = "3.6.58".into();
        launch2.provider_generation_digest = "sha256:new".into();
        runtime.reset(launch2);
        let stop2 = runtime
            .shared
            .active_reset_commands
            .lock()
            .get("r2-h6-m1")
            .cloned()
            .unwrap();
        assert_ne!(stop1, stop2);
        assert!(
            !runtime.shared.pending.lock().contains_key(&stop1),
            "R2-M1: superseded unattempted reset stop must be retired atomically"
        );

        // R2-H6 part 1: fencing ensure:<sid> MUST prevent stop2 from sending.
        runtime
            .shared
            .fenced_commands
            .lock()
            .insert("ensure:r2-h6-m1".into());
        let commands = wire(&runtime).await;
        assert!(
            !commands.iter().any(reset_stop),
            "R2-H6: fenced adopt-only declaration must defer its stop: {commands:?}"
        );
        runtime
            .shared
            .fenced_commands
            .lock()
            .remove("ensure:r2-h6-m1");

        // R2-H6 part 2: simulate reconnect where stop2 was already attempted on
        // the prior connection; denying ensure:<sid> MUST keep stop2 for ACK
        // tracking AND fence it so subsequent send passes never re-emit it.
        runtime.shared.attempted_sends.lock().insert(stop2.clone());
        let commands2 = wire(&runtime).await;
        assert!(!commands2.iter().any(reset_stop));
        assert!(
            runtime.shared.pending.lock().contains_key(&stop2),
            "attempted stop stays pending for reconciliation"
        );
        assert!(
            runtime.shared.fenced_commands.lock().contains(&stop2),
            "R2-H6: attempted stop must be fenced when its declaration is denied"
        );
        let commands3 = wire(&runtime).await;
        assert!(
            !commands3.iter().any(reset_stop),
            "R2-H6: subsequent pass must never re-emit fenced attempted stop: {commands3:?}"
        );
    }

    #[tokio::test]
    async fn stale_denial_respects_shutdown_fence_and_versioned_reset_owner() {
        // R2-M2: denied() ignores shutdown/fenced commands, and when a newer
        // reset takes ownership while an earlier rollback awaits SQL, the old
        // cancellation never mutates the newer reset's state.
        let (hub, runtime, worker, before, old_behavior) =
            named_reload_fixture("r2-m2-owner", None);
        let carry = crate::core::NamedReleaseCarry {
            session_id: "r2-m2-owner".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        let mut launch = worker.launch.clone().unwrap();
        launch.provider_version = "3.6.58".into();
        launch.provider_generation_digest = "sha256:new".into();
        runtime.reset(launch.clone());
        let ensure_ver = runtime
            .shared
            .pending
            .lock()
            .version("ensure:r2-m2-owner")
            .unwrap();
        let cmd = CoreCommand::EnsureSession {
            session: launch.clone(),
        };

        // Shutdown active -> denied() is a strict no-op.
        runtime
            .shared
            .shutdown
            .store(true, super::super::Ordering::Release);
        denied(
            &runtime.shared,
            "ensure:r2-m2-owner".into(),
            ensure_ver,
            &cmd,
        )
        .await
        .unwrap();
        assert!(runtime.shared.resetting.lock().contains("r2-m2-owner"));
        assert!(
            runtime
                .shared
                .pending
                .lock()
                .contains_key("ensure:r2-m2-owner")
        );
        runtime
            .shared
            .shutdown
            .store(false, super::super::Ordering::Release);

        // Fenced command -> denied() is a strict no-op.
        runtime
            .shared
            .fenced_commands
            .lock()
            .insert("ensure:r2-m2-owner".into());
        denied(
            &runtime.shared,
            "ensure:r2-m2-owner".into(),
            ensure_ver,
            &cmd,
        )
        .await
        .unwrap();
        assert!(runtime.shared.resetting.lock().contains("r2-m2-owner"));
        assert!(
            runtime
                .shared
                .pending
                .lock()
                .contains_key("ensure:r2-m2-owner")
        );
    }

    #[tokio::test]
    async fn exited_worker_during_reset_is_not_treated_as_live_survivor() {
        // R2-M3: if the old worker exits (snapshot or Welcome absence) while a
        // reset is active, cancelling the reload MUST NOT treat the stale cached
        // Running entry as a live survivor or release held prompts to it.
        let (hub, runtime, worker, before, old_behavior) =
            named_reload_fixture("r2-m3-exited", None);
        let carry = crate::core::NamedReleaseCarry {
            session_id: "r2-m3-exited".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        let mut launch = worker.launch.clone().unwrap();
        launch.provider_version = "3.6.58".into();
        launch.provider_generation_digest = "sha256:new".into();
        runtime.reset(launch);
        runtime.shared.pending.lock().insert(
            "prompt-m3".into(),
            CoreCommand::Prompt {
                session_id: "r2-m3-exited".into(),
                command_id: "prompt-m3".into(),
                turn_id: "turn-m3".into(),
                content: vec![serde_json::json!({"type": "text", "text": "hold"})],
                cmid: Some("cmid-m3".into()),
                trace: None,
                echo_artifacts: false,
                observe_subagents: false,
                expected_worker_epoch: None,
                acknowledged_uncertain_sequence: None,
            },
        );

        // Old worker emits an Exited snapshot while resetting is active:
        // shared.workers still caches the old Running snapshot, but
        // reset_terminated_epochs records its termination.
        let mut exited = worker.clone();
        exited.state = WorkerState::Exited;
        super::super::snapshot::observe_frame_snapshot(&runtime.shared, &exited);

        let commands = wire(&runtime).await;
        assert!(
            !commands
                .iter()
                .any(|c| matches!(c, CoreCommand::Prompt { .. })),
            "R2-M3: held prompt must NOT be sent to an exited worker"
        );
        let after = hub.session_info("r2-m3-exited").unwrap().meta;
        assert_eq!(after.status, Status::Crashed);
        assert_eq!(
            after.provider_version, "3.6.58",
            "R2-M3: must not roll back pin to an exited worker"
        );
        assert!(hub.has_queued_cmid("r2-m3-exited", "cmid-m3"));
    }

    #[tokio::test]
    async fn a_clear_after_the_update_stop_left_still_sends_its_own_stop() {
        // 2026-12-22, sess-ts61k0pp: the owner cleared the conversation while a
        // Provider update was replacing its worker. The Clear's stop was
        // withheld forever because the update's stop already owned the durable
        // phase, so the replacement never owned its execution environment and
        // the session crashed after the 240-second resume timeout.
        let id = "clear-mid-update";
        let (sink, mut store_rx) = crate::core::StoreSink::channel(
            32,
            std::sync::Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub = Hub::with_store(Some(sink));
        hub.create_local_session(
            id.into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub.set_status(id, Status::Running, None);
        let mut worker = super::super::tests::snapshot(id);
        worker.state = WorkerState::Running;
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();

        let acks = hub.store_ack_sink();
        let writer = tokio::spawn(async move {
            let mut stop_owner = None;
            while let Some(write) = store_rx.recv().await {
                match write {
                    crate::core::StoreWrite::ReloadProviderWithRollback {
                        ack_id: Some(ack),
                        ..
                    } => acks.complete(ack, Ok(true)),
                    // The store lets one stop own the durable phase.
                    crate::core::StoreWrite::MarkReloadStopAttempted {
                        rollback_value,
                        ack_id: Some(ack),
                        ..
                    } => {
                        let stop = rollback_value["stop_command_id"].clone();
                        let owner = stop_owner.get_or_insert_with(|| stop.clone());
                        acks.complete(ack, Ok(*owner == stop));
                    }
                    _ => {}
                }
            }
        });

        let before = hub.session_info(id).unwrap().meta;
        let behavior = crate::provider::legacy_behavior("codex");
        hub.begin_provider_reload(&before, "3.6.58", "sha256:new", &behavior, false, None)
            .unwrap();
        let mut update = worker.launch.clone().unwrap();
        update.provider_version = "3.6.58".into();
        update.provider_generation_digest = "sha256:new".into();
        update.provider_behavior = Some(behavior);

        let mut stops = Vec::new();
        for clear in [false, true] {
            if clear {
                hub.prepare_context_reset(id);
                update.agent_session_id = None;
            }
            runtime.reset(update.clone());
            let declared = wire(&runtime).await;
            assert!(
                declared
                    .iter()
                    .any(|command| matches!(command, CoreCommand::EnsureSession { .. })),
                "{declared:?}"
            );
            handle_ensure_command_ack(&runtime.shared, id, None, true, None).await;
            let sent = wire(&runtime).await;
            let stop = sent.iter().find(|command| reset_stop(command)).cloned();
            stops.push(stop.unwrap_or_else(|| panic!("clear={clear} sent no stop: {sent:?}")));
        }
        assert_ne!(
            serde_json::to_value(&stops[0]).unwrap(),
            serde_json::to_value(&stops[1]).unwrap()
        );

        drop(runtime);
        drop(hub);
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn machine_pre_effect_stop_refusal_triggers_guarded_rollback() {
        // R2-M4: after StopAttempted is durably persisted for stop_id, a
        // correlated Machine refusal with RESET_REFUSED_BEFORE_EFFECT_PREFIX
        // authorizes guarded FIFO rollback and keeps the healthy named worker.
        let (sink, mut store_rx) = crate::core::StoreSink::channel(
            32,
            std::sync::Arc::new(crate::core::PersistenceHealth::default()),
        );
        let (hub, runtime, worker, before, old_behavior) =
            named_reload_fixture("r2-m4-refusal", Some(sink));
        let carry = crate::core::NamedReleaseCarry {
            session_id: "r2-m4-refusal".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        let mut update = worker.launch.clone().unwrap();
        update.provider_version = "3.6.58".into();
        update.provider_generation_digest = "sha256:new".into();
        runtime.reset(update);
        let stop_id = runtime
            .shared
            .active_reset_commands
            .lock()
            .get("r2-m4-refusal")
            .cloned()
            .unwrap();

        let acks = hub.store_ack_sink();
        let writer = tokio::spawn(async move {
            while let Some(write) = store_rx.recv().await {
                match write {
                    crate::core::StoreWrite::ReloadProviderWithRollback {
                        ack_id: Some(id),
                        ..
                    }
                    | crate::core::StoreWrite::MarkReloadStopAttempted {
                        ack_id: Some(id), ..
                    }
                    | crate::core::StoreWrite::Barrier {
                        session_id: None,
                        ack_id: Some(id),
                        ..
                    }
                    | crate::core::StoreWrite::RollbackProvider {
                        ack_id: Some(id), ..
                    } => {
                        acks.complete(id, Ok(true));
                    }
                    _ => {}
                }
            }
        });

        assert!(matches!(
            hub.persist_reload_stop_attempted("r2-m4-refusal", &stop_id, Duration::from_secs(5))
                .await,
            crate::core::StopAttemptOutcome::Confirmed
        ));

        // Machine sends correlated pre-effect refusal ACK for stop_id.
        let stop_cmd = runtime.shared.pending.lock().remove(&stop_id);
        super::super::apply_command_ack(
            &runtime.shared,
            "r2-m4-refusal".into(),
            stop_id,
            false,
            Some(crate::generation_retention::RESET_REFUSED_BEFORE_EFFECT_REASON.to_owned()),
            stop_cmd,
            false,
        )
        .await;

        let after = hub.session_info("r2-m4-refusal").unwrap().meta;
        assert_eq!(after.status, Status::Running);
        assert_eq!(after.provider_version, "3.6.56");
        assert_eq!(after.provider_generation_digest, "sha256:old");
        assert!(
            !runtime.shared.resetting.lock().contains("r2-m4-refusal"),
            "resetting flag cleared after guarded pre-effect rollback"
        );

        drop(runtime);
        drop(hub);
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn r3_workspace_and_notice_recovery_resets_stage_adopt_only_ensure_and_wait_for_ack() {
        let hub = Hub::new();
        for sid in ["r3-h9-ws", "r3-h9-nr"] {
            hub.create_local_session(
                sid.into(),
                "codex".into(),
                "/tmp".into(),
                "test".into(),
                crate::model::SessionOrigin::Web,
                false,
            );
        }
        let w_ws = super::super::tests::snapshot("r3-h9-ws");
        let w_nr = super::super::tests::snapshot("r3-h9-nr");
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![w_ws.clone(), w_nr.clone()]);
        runtime.connect_for_test();

        // Both workspace replacement reset and notice-recovery reset must route
        // through `stage_reset_commands`, emitting adopt-only Ensure first and
        // holding back StopSession until Machine accepts Ensure (R3-H9, R3-M17).
        let mut ws_launch = w_ws.launch.clone().unwrap();
        ws_launch.cwd = "/tmp/replaced-ws".into();
        runtime
            .shared
            .declarations
            .lock()
            .insert("r3-h9-ws".into(), ws_launch);
        super::super::reset_after_workspace_replacement(&runtime.shared, "r3-h9-ws");
        super::super::notice_recovery::reset_shared(
            &runtime.shared,
            w_nr.launch.clone().unwrap(),
            None,
        );

        let pass1 = wire(&runtime).await;
        for sid in ["r3-h9-ws", "r3-h9-nr"] {
            assert!(
                pass1.iter().any(|c| matches!(
                    c,
                    CoreCommand::EnsureSession { session }
                        if session.session_id == sid && session.adopt_only
                )),
                "expected adopt_only EnsureSession for {sid}: {pass1:?}"
            );
            assert!(
                !pass1.iter().any(|c| matches!(
                    c,
                    CoreCommand::StopSession { session_id, command_id }
                        if session_id == sid && command_id.starts_with("reset-")
                )),
                "StopSession for {sid} must wait for correlated Ensure ACK: {pass1:?}"
            );
        }
        for sid in ["r3-h9-ws", "r3-h9-nr"] {
            handle_ensure_command_ack(&runtime.shared, sid, None, true, None).await;
        }
        let pass2 = wire(&runtime).await;
        for sid in ["r3-h9-ws", "r3-h9-nr"] {
            assert!(
                pass2.iter().any(|c| matches!(
                    c,
                    CoreCommand::StopSession { session_id, command_id }
                        if session_id == sid && command_id.starts_with("reset-")
                )),
                "expected StopSession after Ensure ACK for {sid}: {pass2:?}"
            );
        }
    }

    #[tokio::test]
    async fn r3_machine_ensure_refusal_cancels_unattempted_reset_and_fences_attempted_stop() {
        // Part 1: Machine refuses EnsureSession while reset stop is unattempted
        // -> cancels reset pair cleanly and restores live worker Running status.
        let hub = Hub::new();
        hub.create_local_session(
            "r3-m15-cancel".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let mut worker = super::super::tests::snapshot("r3-m15-cancel");
        worker.state = WorkerState::Running;
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();
        runtime.reset(worker.launch.clone().unwrap());
        let pass1 = wire(&runtime).await;
        assert!(
            pass1
                .iter()
                .any(|c| matches!(c, CoreCommand::EnsureSession { .. }))
        );
        assert!(!pass1.iter().any(reset_stop));

        // Stale synthetic ACK for a different version is ignored (R3-M15).
        let current_ver = runtime
            .shared
            .pending
            .lock()
            .version("ensure:r3-m15-cancel")
            .unwrap();
        handle_ensure_command_ack(
            &runtime.shared,
            "r3-m15-cancel",
            Some(current_ver + 99),
            false,
            Some("stale version"),
        )
        .await;
        assert!(runtime.shared.resetting.lock().contains("r3-m15-cancel"));

        // Matching Machine refusal cancels the unattempted reset pair cleanly.
        handle_ensure_command_ack(
            &runtime.shared,
            "r3-m15-cancel",
            None,
            false,
            Some("Machine rejected adopt_only declaration"),
        )
        .await;
        assert!(!runtime.shared.resetting.lock().contains("r3-m15-cancel"));
        assert!(!runtime.pending_for_test().iter().any(reset_stop));
        assert_eq!(hub.status("r3-m15-cancel"), Some(Status::Running));

        // Part 2: When StopSession was already attempted on a prior connection,
        // a Machine Ensure refusal fences the stop instead of dropping it.
        hub.create_local_session(
            "r3-m15-fence".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let w2 = super::super::tests::snapshot("r3-m15-fence");
        let rt2 = RemoteRuntime::for_test(hub.clone(), vec![w2.clone()]);
        rt2.connect_for_test();
        rt2.reset(w2.launch.clone().unwrap());
        let _ = wire(&rt2).await;
        let stop_id = rt2
            .shared
            .active_reset_commands
            .lock()
            .get("r3-m15-fence")
            .cloned()
            .unwrap();
        rt2.shared.attempted_sends.lock().insert(stop_id.clone());

        handle_ensure_command_ack(
            &rt2.shared,
            "r3-m15-fence",
            None,
            false,
            Some("Machine rejected re-staged Ensure"),
        )
        .await;
        assert!(
            rt2.shared.pending.lock().get(&stop_id).is_some(),
            "already-attempted reset stop must stay pending for authoritative ACK"
        );
        assert!(
            rt2.shared.fenced_commands.lock().contains(&stop_id),
            "already-attempted reset stop must be fenced from re-dispatch"
        );
    }

    #[tokio::test]
    async fn r3_stale_reset_ack_cannot_clobber_newer_reload_and_reconnect_reconciles_gone_worker() {
        let hub = Hub::new();
        hub.create_local_session(
            "r3-m12".into(),
            "codex".into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let mut worker = super::super::tests::snapshot("r3-m12");
        worker.state = WorkerState::Running;
        worker.worker_epoch = "epoch-v1".into();
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.clone()]);
        runtime.connect_for_test();

        // R3-H4: ReloadFenceGuard installs the fence before Hub publication and
        // unwinds cleanly if dropped armed (e.g. begin_provider_reload error).
        {
            let guard = runtime.begin_reload_fence("r3-m12");
            assert!(runtime.shared.resetting.lock().contains("r3-m12"));
            drop(guard);
        }
        assert!(!runtime.shared.resetting.lock().contains("r3-m12"));

        // Start reset #1, then supersede it with reset #2.
        runtime.reset(worker.launch.clone().unwrap());
        let stop_1 = runtime
            .shared
            .active_reset_commands
            .lock()
            .get("r3-m12")
            .cloned()
            .unwrap();
        runtime.reset(worker.launch.clone().unwrap());
        let stop_2 = runtime
            .shared
            .active_reset_commands
            .lock()
            .get("r3-m12")
            .cloned()
            .unwrap();
        assert_ne!(stop_1, stop_2);
        hub.set_status("r3-m12", Status::Starting, None);

        // R3-M12: a late rejection ACK for stop_1 MUST be treated as Superseded
        // and MUST NOT clear reset #2 or flip Hub status to Crashed.
        let disp = complete_current_reset_ack(
            &runtime.shared,
            "r3-m12",
            &stop_1,
            false,
            Some("stale stop failed"),
        )
        .await;
        assert!(matches!(disp, ResetAckDisposition::Superseded));
        assert!(runtime.shared.resetting.lock().contains("r3-m12"));
        assert_eq!(
            runtime
                .shared
                .active_reset_commands
                .lock()
                .get("r3-m12")
                .map(String::as_str),
            Some(stop_2.as_str())
        );
        assert_eq!(hub.status("r3-m12"), Some(Status::Starting));

        // R3-M13: reconnect Welcome omitting the old resetting worker reconciles
        // liveness via `update_worker_snapshots` (recording reset_terminated_epochs
        // and pruning stale worker cache) so a subsequent cancellation fails
        // closed to Crashed instead of restoring stale Running!
        super::super::update_worker_snapshots(
            &runtime.shared,
            Vec::new(),
            crate::runtime_wire::PROTOCOL_VERSION,
        )
        .await;
        assert!(
            !runtime.shared.workers.lock().contains_key("r3-m12"),
            "R3-M13: reconnect Welcome omitting old worker must prune stale worker cache"
        );
        assert!(
            runtime
                .shared
                .reset_terminated_epochs
                .lock()
                .contains(&("r3-m12".to_owned(), "epoch-v1".to_owned())),
            "R3-M13: reconnect Welcome omitting old worker must record terminated epoch"
        );
    }

    #[tokio::test]
    async fn r3_timed_out_reload_commit_and_stop_attempt_wake_notify_on_async_settlement() {
        let (store_tx, mut store_rx) = crate::core::StoreSink::channel(
            32,
            std::sync::Arc::new(crate::core::PersistenceHealth::default()),
        );
        let (hub, _runtime, _worker, before, old_behavior) =
            named_reload_fixture("r3-m14", Some(store_tx));
        let carry = crate::core::NamedReleaseCarry {
            session_id: "r3-m14".into(),
            auth_generation: 2,
            version: "3.6.58".into(),
            digest: "sha256:new".into(),
        };
        hub.begin_provider_reload(
            &before,
            "3.6.58",
            "sha256:new",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        let acks = hub.store_ack_sink();
        let commit_ack_id = loop {
            if let crate::core::StoreWrite::ReloadProviderWithRollback { ack_id, .. } =
                store_rx.recv().await.unwrap()
            {
                break ack_id.unwrap();
            }
        };

        let (wake_tx, mut wake_rx) = tokio::sync::mpsc::unbounded_channel();
        // Short timeout returns PendingRetry and spawns one wake waiter.
        assert!(matches!(
            hub.confirm_provider_reload_committed_with_wake(
                "r3-m14",
                ("3.6.58", "sha256:new"),
                Duration::from_millis(5),
                Some(wake_tx.clone()),
            )
            .await,
            crate::core::ReloadCommitOutcome::PendingRetry
        ));
        assert!(wake_rx.try_recv().is_err());

        // Completing commit_ack asynchronously MUST wake the channel and confirm!
        acks.complete(commit_ack_id, Ok(true));
        tokio::time::timeout(Duration::from_secs(2), wake_rx.recv())
            .await
            .expect("commit settlement must wake command pump")
            .expect("wake channel open");
        assert!(matches!(
            hub.confirm_provider_reload_committed_with_wake(
                "r3-m14",
                ("3.6.58", "sha256:new"),
                Duration::from_millis(5),
                Some(wake_tx.clone()),
            )
            .await,
            crate::core::ReloadCommitOutcome::Confirmed
        ));

        // Same for persist_reload_stop_attempted_with_wake!
        assert!(matches!(
            hub.persist_reload_stop_attempted_with_wake(
                "r3-m14",
                "reset-m14",
                Duration::from_millis(5),
                Some(wake_tx.clone()),
            )
            .await,
            crate::core::StopAttemptOutcome::PendingRetry { .. }
        ));
        let stop_ack_id = loop {
            if let crate::core::StoreWrite::MarkReloadStopAttempted { ack_id, .. } =
                store_rx.recv().await.unwrap()
            {
                break ack_id.unwrap();
            }
        };
        acks.complete(stop_ack_id, Ok(true));
        tokio::time::timeout(Duration::from_secs(2), wake_rx.recv())
            .await
            .expect("stop_attempted settlement must wake command pump")
            .expect("wake channel open");
        assert!(matches!(
            hub.persist_reload_stop_attempted_with_wake(
                "r3-m14",
                "reset-m14",
                Duration::from_millis(5),
                Some(wake_tx),
            )
            .await,
            crate::core::StopAttemptOutcome::Confirmed
        ));
    }

    /// Who waits for storage before a stop leaves finds that its reload is over by
    /// then, and perhaps that another one has begun. That one keeps its record.
    #[tokio::test]
    async fn a_stop_does_not_bring_back_the_record_of_its_ended_reload() {
        use crate::core::{ReloadCommitOutcome, StopAttemptOutcome, StoreWrite};
        const S: &str = "s";
        const NEW: (&str, &str) = ("3.6.58", "sha256:new");
        const NEWER: (&str, &str) = ("3.6.59", "sha256:newer");
        for (next, stop_is_written) in [
            (None, false),
            (Some(NEW), false),
            (Some(NEWER), false),
            (None, true),
            (Some(NEW), true),
            (Some(NEWER), true),
        ] {
            let case = format!("{next:?} {stop_is_written}");
            let health = std::sync::Arc::new(crate::core::PersistenceHealth::default());
            let (sink, mut writes) = crate::core::StoreSink::channel(64, health);
            let (hub, _runtime, _worker, _, behavior) = named_reload_fixture(S, Some(sink));
            let begin = |(version, digest): (&str, &str)| {
                let expected = hub.session_info(S).unwrap().meta;
                let carry = crate::core::NamedReleaseCarry {
                    session_id: S.into(),
                    auth_generation: 2,
                    version: version.into(),
                    digest: digest.into(),
                };
                hub.begin_provider_reload(
                    &expected,
                    version,
                    digest,
                    &behavior,
                    false,
                    Some(&carry),
                )
                .unwrap();
            };
            let mut asked = |stop: bool| loop {
                match writes.try_recv().ok()? {
                    StoreWrite::ReloadProviderWithRollback { ack_id, .. } if !stop => {
                        return ack_id;
                    }
                    StoreWrite::MarkReloadStopAttempted { ack_id, .. } if stop => return ack_id,
                    _ => {}
                }
            };
            let acks = hub.store_ack_sink();
            let wait = Duration::from_secs(5);
            begin(NEW);
            let written = asked(false).unwrap();
            let stop = hub.persist_reload_stop_attempted(S, "reset-1", wait);
            tokio::pin!(stop);
            assert!(futures::poll!(&mut stop).is_pending(), "{case}");
            let mut stop_written = None;
            if stop_is_written {
                acks.complete(written, Ok(true));
                assert!(futures::poll!(&mut stop).is_pending(), "{case}");
                stop_written = Some(asked(true).expect("the stop is written"));
            }
            // The reload ends, and a person may begin another.
            hub.set_status(S, Status::Running, None);
            assert!(!hub.has_provider_reload_rollback(S), "{case}");
            if let Some(next) = next {
                begin(next);
            }
            let key = Hub::rollback_setting_key(S);
            let known = hub.setting(&key);
            assert_eq!(
                known.as_ref().is_some_and(|it| !it.is_null()),
                next.is_some()
            );
            let next_written = asked(false);

            acks.complete(stop_written.unwrap_or(written), Ok(true));
            let stop = stop.await;
            // The stop is not for whatever the session has now.
            assert!(
                matches!(stop, StopAttemptOutcome::DefinitivelyRejected(_)),
                "{case}"
            );
            if !stop_is_written {
                assert!(asked(true).is_none(), "{case}: nothing is written for it");
            }
            assert_eq!(hub.setting(&key), known, "{case}");
            let Some(next) = next else {
                assert!(!hub.has_provider_reload_rollback(S), "{case}");
                continue;
            };
            // Storage refuses the other one, and that is what it hears.
            acks.complete(next_written.unwrap(), Ok(false));
            let outcome = hub.confirm_provider_reload_committed_with_wake(S, next, wait, None);
            assert!(
                matches!(
                    outcome.await,
                    ReloadCommitOutcome::DefinitivelyRejected { .. }
                ),
                "{case}"
            );
        }
    }

    /// The declaration of a reload is denied while a person begins another one, to
    /// the same release. What is cancelled is the first.
    #[tokio::test]
    async fn a_cancelled_reload_spares_the_one_that_came_after() {
        const S: &str = "s";
        const NEW: (&str, &str) = ("3.6.58", "sha256:new");
        let health = std::sync::Arc::new(crate::core::PersistenceHealth::default());
        let (sink, _writes) = crate::core::StoreSink::channel(64, health);
        let (hub, runtime, worker, _, behavior) = named_reload_fixture(S, Some(sink));
        let begin = || {
            let fence = runtime.begin_reload_fence(S);
            let owner = runtime.shared.active_reset_owners.lock()[S];
            let expected = hub.session_info(S).unwrap().meta;
            let carry = crate::core::NamedReleaseCarry {
                session_id: S.into(),
                auth_generation: 2,
                version: NEW.0.into(),
                digest: NEW.1.into(),
            };
            hub.begin_provider_reload(&expected, NEW.0, NEW.1, &behavior, false, Some(&carry))
                .unwrap();
            fence.disarm();
            (hub.provider_reload_operation(S), owner)
        };
        let (first, cancels) = begin();
        hub.set_status(S, Status::Running, None);
        let (second, _) = begin();
        assert!(second.is_some() && first != second);
        let update = hub.session_info(S).unwrap().meta.provider_update;
        assert!(update.is_some());

        let cancelled =
            cancel_claimed_reset(&runtime.shared, S, NEW, "reset-1", cancels, None).await;
        assert_eq!(cancelled, CancelOutcome::Superseded);
        // The other one begins just after the cancellation has seen that it may go on.
        let prepared = hub.prepare_provider_reload_rollback(
            S,
            Some(&worker),
            NEW,
            first.as_deref(),
            false,
            None,
        );
        assert!(matches!(
            prepared,
            crate::core::PrepareProviderReloadRollback::Superseded
        ));
        assert_eq!(hub.provider_reload_operation(S), second);
        let after = hub.session_info(S).unwrap().meta.provider_update;
        assert_eq!(
            after.map(|it| it.started_at_ms),
            update.map(|it| it.started_at_ms)
        );
    }
}
