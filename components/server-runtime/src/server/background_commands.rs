//! Controller orchestration for Target Machine background commands
//! (`docs/antigravity-d3-background-commands.md` §5–§6).

pub(super) mod leased;
pub mod reconcile;
pub mod rules;
pub mod start;
pub mod start_effect;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;

use super::{AppState, managed_calls::moved_session::follow::Follower, task_actor::starts::Starts};
use crate::core::WorkOwner;
use crate::machine_control::background_command::{
    BackgroundCommandRpcError, stop_session_background_commands,
};
use crate::machine_protocol::background_command::{
    Command, MAX_READ_BYTES, MAX_READ_WAIT_MS, Response, TerminalReport,
};
use crate::store::NoticeDeliveryState;
use crate::store::background_commands::{
    AdmitBackgroundCommand, AdmitBackgroundCommandOutcome, BackgroundCleanupState,
    BackgroundCommandRecord, COMMAND_PREVIEW_MAX_BYTES, completion_id_for_bg_command,
    sanitize_store_text,
};

/// Maximum synchronous wait for Target Machine's verified spawn ack before
/// returning `Uncertain` (`docs/antigravity-d3-background-commands.md` §5.3).
pub const SYNC_START_ACK_TIMEOUT: Duration = Duration::from_secs(5);
/// Total detached RPC timeout for `Command::Start` on the control lane.
const DETACHED_START_RPC_TIMEOUT: Duration = Duration::from_secs(20);
/// RPC timeout for `Command::Stop` on the control lane.
const STOP_RPC_TIMEOUT: Duration = Duration::from_secs(20);
/// Default background command TTL in seconds (10 minutes).
pub const DEFAULT_TIMEOUT_SECONDS: u64 = 600;
/// Maximum allowed background command TTL in seconds (4 hours).
pub const MAX_TIMEOUT_SECONDS: u64 = 14_400;
/// Maximum tail preview characters embedded in a completion notice prompt.
const NOTICE_TAIL_MAX_CHARS: usize = 2_048;

/// Controller-wide in-memory coordination state for background commands.
#[derive(Default)]
pub struct Coordinator {
    /// `command_id`s currently awaiting initial Target Machine `Start` RPC.
    /// Excluded from 30 s online `Reconcile` so an in-flight `Start` is never
    /// tombstoned prematurely.
    inflight_starts: Mutex<HashSet<String>>,
    /// Sessions known to have started a background command in this lifetime (or
    /// restored with active/unconfirmed rows), used to route synchronous local
    /// `session_trash::delete_now` through async `StopScope(Session)` confirmation.
    sessions_with_bg: Mutex<HashSet<String>>,
    /// Whole starts for the actors of commands, once these have moved.
    starts: Starts,
    /// Of the sessions with actors.
    follower: Follower,
    /// Notices that came while nobody had their session.
    kept: Mutex<Vec<(String, String)>>,
}

impl Coordinator {
    pub(crate) fn mark_inflight(&self, command_id: &str) {
        self.inflight_starts.lock().insert(command_id.to_owned());
    }

    pub(crate) fn clear_inflight(&self, command_id: &str) {
        self.inflight_starts.lock().remove(command_id);
    }

    pub(crate) fn is_inflight(&self, command_id: &str) -> bool {
        self.inflight_starts.lock().contains(command_id)
    }

    pub fn note_session_active(&self, session_id: &str) {
        self.sessions_with_bg.lock().insert(session_id.to_owned());
    }

    pub fn clear_session_hint(&self, session_id: &str) {
        self.sessions_with_bg.lock().remove(session_id);
    }

    #[must_use]
    pub fn may_have_active_commands(&self, session_id: &str) -> bool {
        self.sessions_with_bg.lock().contains(session_id)
    }
}

#[derive(Debug, Clone)]
pub struct StartParams {
    pub session_id: String,
    pub owner_user_id: String,
    pub provider_account_id: String,
    pub target_machine_id: String,
    pub workspace_root: String,
    pub source_path: Option<String>,
    pub operation_id: String,
    pub command: String,
    pub cwd: Option<String>,
    pub timeout_seconds: u64,
    pub expected_clear_generation: Option<i64>,
}

#[derive(Debug, Clone)]
pub enum StartOutcome {
    Running(BackgroundCommandRecord),
    Replayed(BackgroundCommandRecord),
    Uncertain {
        command_id: String,
        operation_id: String,
    },
}

#[derive(Debug, Clone)]
pub enum CommandError {
    Refused { code: String, message: String },
    Uncertain { message: String },
    Internal(String),
}

#[derive(Debug, Clone)]
pub struct ReadResult {
    pub record: BackgroundCommandRecord,
    pub output: String,
    pub next_offset: u64,
    pub total_bytes: u64,
    pub truncated: bool,
    pub output_evicted: bool,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Deterministic SHA-256 fingerprint of a `commands.start` payload for
/// idempotent replay vs `operation_conflict` detection.
#[must_use]
pub fn hash_start_args(command: &str, cwd: Option<&str>, timeout_seconds: u64) -> String {
    let canonical = serde_json::json!({
        "command": command,
        "cwd": cwd,
        "timeout_seconds": timeout_seconds,
    });
    crate::admin::hex_sha256(canonical.to_string().as_bytes())
}

/// Format the structured `[Matrix]` completion notice injected into the session
/// transcript when a background command reaches a terminal state.
#[must_use]
pub fn format_completion_notice(record: &BackgroundCommandRecord) -> String {
    let duration_ms = match (
        record.started_at_ms.or(Some(record.created_at_ms)),
        record.finished_at_ms,
    ) {
        (Some(start), Some(end)) => end.saturating_sub(start),
        _ => 0,
    };
    let mut lines = vec![format!(
        "[Matrix] Background command {} finished with status={}",
        record.command_id,
        record.state.as_str()
    )];
    let mut meta = Vec::new();
    if let Some(code) = record.exit_code {
        meta.push(format!("exit_code={code}"));
    }
    if let Some(reason) = record.reason.as_deref().filter(|r| !r.is_empty()) {
        meta.push(format!("reason={reason}"));
    }
    meta.push(format!("duration_ms={duration_ms}"));
    meta.push(format!("output_bytes={}", record.output_total_bytes));
    if record.output_truncated {
        meta.push("truncated=true".to_owned());
    }
    lines.push(meta.join(" "));
    if !record.command_preview.is_empty() {
        // A cut loses up to three more bytes, so that no character is split. The
        // row does not say whether a text of just this length was cut.
        let cut = if record.command_preview.len() + 3 >= COMMAND_PREVIEW_MAX_BYTES {
            format!(" (may be cut, only its first {COMMAND_PREVIEW_MAX_BYTES} bytes are kept)")
        } else {
            String::new()
        };
        lines.push(format!("command{cut}: {}", record.command_preview));
    }
    if let Some(preview) = record.output_preview.as_deref().filter(|s| !s.is_empty()) {
        let tail: String = if preview.chars().count() > NOTICE_TAIL_MAX_CHARS {
            let skip = preview.chars().count() - NOTICE_TAIL_MAX_CHARS;
            format!("...{}", preview.chars().skip(skip).collect::<String>())
        } else {
            preview.to_owned()
        };
        lines.push("output_tail:".to_owned());
        lines.push(tail);
    }
    lines.push(format!(
        "Use cowboy.commands.read(\"{}\") or commands.read for full output.",
        record.command_id
    ));
    lines.join("\n")
}

/// Admit and start a background command on the session's Target Machine,
/// waiting up to [`SYNC_START_ACK_TIMEOUT`] (5 s) for verified spawn ack.
pub async fn start_command(
    state: &Arc<AppState>,
    params: StartParams,
) -> Result<StartOutcome, CommandError> {
    if state.hub.work_owner(&params.session_id) != WorkOwner::Actor {
        return admit_and_start(state, params).await;
    }
    // Between its lease and its start there is more than one commit, and a caller that
    // goes away must not stop it halfway.
    let state = Arc::clone(state);
    let started = tokio::spawn(async move { admit_and_start(&state, params).await });
    started
        .await
        .unwrap_or_else(|error| Err(CommandError::Internal(error.to_string())))
}

async fn admit_and_start(
    state: &Arc<AppState>,
    params: StartParams,
) -> Result<StartOutcome, CommandError> {
    let Some(store) = state.store.as_ref() else {
        return Err(CommandError::Refused {
            code: "store_unavailable".into(),
            message: "durable store is required for background commands".into(),
        });
    };
    if !(1..=MAX_TIMEOUT_SECONDS).contains(&params.timeout_seconds) {
        return Err(CommandError::Refused {
            code: "invalid_timeout".into(),
            message: format!("timeout_seconds must be between 1 and {MAX_TIMEOUT_SECONDS}"),
        });
    }
    if !state
        .machine_control
        .background_commands_ready(&params.target_machine_id)
    {
        if let Some((_, proto)) = state
            .machine_control
            .connection_protocol(&params.target_machine_id)
            && proto < crate::machine_protocol::BACKGROUND_COMMANDS_PROTOCOL_VERSION
        {
            return Err(CommandError::Refused {
                code: "machine_upgrade_required".into(),
                message: format!(
                    "Target Machine {} is on protocol {proto}; background commands require protocol {}",
                    params.target_machine_id,
                    crate::machine_protocol::BACKGROUND_COMMANDS_PROTOCOL_VERSION
                ),
            });
        }
        return Err(CommandError::Refused {
            code: "background_commands_unavailable".into(),
            message: format!(
                "Target Machine {} does not have background commands ready",
                params.target_machine_id
            ),
        });
    }

    // Asked before anything is marked: a caller that goes away while this waits leaves
    // nothing behind.
    let through_actor = (store.background_commands_have_moved().await)
        .map_err(|error| CommandError::Internal(format!("{error:#}")))?;
    let now = now_ms();
    let deadline_ms =
        now.saturating_add(i64::try_from(params.timeout_seconds * 1000).unwrap_or(600_000));
    let args_hash = hash_start_args(
        &params.command,
        params.cwd.as_deref(),
        params.timeout_seconds,
    );
    let command_id = cowboy::model::short_id::mint_m("bg");
    let cwd_display = params
        .cwd
        .clone()
        .unwrap_or_else(|| params.workspace_root.clone());

    let new = AdmitBackgroundCommand {
        command_id: command_id.clone(),
        session_id: params.session_id.clone(),
        owner_user_id: params.owner_user_id.clone(),
        provider_account_id: params.provider_account_id.clone(),
        target_machine_id: params.target_machine_id.clone(),
        operation_id: params.operation_id.clone(),
        args_hash,
        expected_clear_generation: params.expected_clear_generation,
        command_preview: params.command.clone(),
        cwd: cwd_display,
        deadline_ms,
        now_ms: now,
    };
    let admitted = match state.hub.work_owner(&params.session_id) {
        WorkOwner::Actor => leased::admit(state, store, new).await,
        // The fence of a session that nobody has refuses it.
        WorkOwner::Hub | WorkOwner::Nobody => store.admit_background_command(new).await,
    };
    let admitted = match admitted {
        Ok(AdmitBackgroundCommandOutcome::Admitted(rec)) => rec,
        Ok(AdmitBackgroundCommandOutcome::Replayed(rec)) => {
            return Ok(StartOutcome::Replayed(rec));
        }
        Ok(AdmitBackgroundCommandOutcome::Refused { code, message }) => {
            return Err(CommandError::Refused {
                code: code.to_owned(),
                message,
            });
        }
        Err(err) => return Err(CommandError::Internal(format!("{err:#}"))),
    };

    state
        .background_commands
        .mark_inflight(&admitted.command_id);
    state
        .background_commands
        .note_session_active(&admitted.session_id);
    if through_actor {
        return start::through_actor(state, store, admitted, params).await;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    spawn_detached_start(Arc::clone(state), admitted.clone(), params, tx);

    match tokio::time::timeout(SYNC_START_ACK_TIMEOUT, rx).await {
        Ok(Ok(Ok(running))) => Ok(StartOutcome::Running(running)),
        Ok(Ok(Err(err))) => Err(err),
        Ok(Err(_)) | Err(_) => Ok(StartOutcome::Uncertain {
            command_id: admitted.command_id,
            operation_id: admitted.operation_id,
        }),
    }
}

fn spawn_detached_start(
    state: Arc<AppState>,
    admitted: BackgroundCommandRecord,
    params: StartParams,
    reply_tx: tokio::sync::oneshot::Sender<Result<BackgroundCommandRecord, CommandError>>,
) {
    tokio::spawn(async move {
        let rpc_res = state
            .machine_control
            .background_command(
                &params.target_machine_id,
                Command::Start {
                    command_id: admitted.command_id.clone(),
                    session_id: params.session_id.clone(),
                    account_id: params.provider_account_id.clone(),
                    workspace_root: params.workspace_root,
                    source_path: params.source_path,
                    cwd: params.cwd,
                    command: params.command,
                    deadline_ms: admitted.deadline_ms,
                },
                DETACHED_START_RPC_TIMEOUT,
            )
            .await;

        let Some(store) = state.store.as_ref() else {
            state
                .background_commands
                .clear_inflight(&admitted.command_id);
            return;
        };
        let now = now_ms();
        match rpc_res {
            Ok(Response::Started {
                started_at_ms,
                deadline_ms,
                ..
            }) => {
                let _ = store
                    .mark_background_command_running(
                        &admitted.command_id,
                        started_at_ms,
                        deadline_ms,
                        now,
                    )
                    .await;
                state
                    .background_commands
                    .clear_inflight(&admitted.command_id);
                let refreshed = store
                    .background_command(&admitted.session_id, &admitted.command_id)
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or(admitted);
                let _ = reply_tx.send(Ok(refreshed));
            }
            Ok(Response::Refused { code, message }) => {
                settle_start_refusal(&state, store, &admitted, code, message, reply_tx).await;
            }
            Err(BackgroundCommandRpcError::NotDispatched(code)) => {
                settle_start_refusal(
                    &state,
                    store,
                    &admitted,
                    code.clone(),
                    format!("background command start not dispatched: {code}"),
                    reply_tx,
                )
                .await;
            }
            Err(BackgroundCommandRpcError::Uncertain(msg)) => {
                // Leave `starting` for 30 s online Reconcile to resolve cleanly.
                state
                    .background_commands
                    .clear_inflight(&admitted.command_id);
                let _ = reply_tx.send(Err(CommandError::Uncertain { message: msg }));
            }
            Ok(_) => {
                state
                    .background_commands
                    .clear_inflight(&admitted.command_id);
                let _ = reply_tx.send(Err(CommandError::Uncertain {
                    message: "unexpected response to background command start".into(),
                }));
            }
        }
    });
}

async fn settle_start_refusal(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    admitted: &BackgroundCommandRecord,
    code: String,
    message: String,
    reply_tx: tokio::sync::oneshot::Sender<Result<BackgroundCommandRecord, CommandError>>,
) {
    // If caller already timed out (`reply_tx.is_closed()`), we MUST enqueue a
    // failure notice so the agent is never left silently without a notification!
    let post_return = reply_tx.is_closed();
    let now = now_ms();
    let end = rules::refused(admitted, &code, &message, post_return, now);
    let settled = store.settle_background_command(end).await.ok().flatten();
    state
        .background_commands
        .clear_inflight(&admitted.command_id);
    leased::follow_soon(state, &admitted.session_id, &admitted.command_id);
    if post_return {
        if let Some(rec) = settled {
            submit_bg_notice_if_enqueued(state, &rec).await;
        }
    } else {
        let _ = reply_tx.send(Err(CommandError::Refused { code, message }));
    }
}

/// Stop a single background command belonging to `session_id`.
pub async fn stop_command(
    state: &Arc<AppState>,
    session_id: &str,
    command_id: &str,
    reason: &str,
) -> Result<BackgroundCommandRecord, CommandError> {
    let Some(store) = state.store.as_ref() else {
        return Err(CommandError::Refused {
            code: "store_unavailable".into(),
            message: "durable store unavailable".into(),
        });
    };
    let Some(rec) = store
        .background_command(session_id, command_id)
        .await
        .map_err(|e| CommandError::Internal(format!("{e:#}")))?
    else {
        return Err(CommandError::Refused {
            code: "not_found".into(),
            message: format!("background command {command_id} not found in session"),
        });
    };
    if rec.state.is_terminal() && rec.cleanup_state == BackgroundCleanupState::Confirmed {
        withdraw_notice_with_reason(state, session_id, command_id, "stopped_by_caller").await;
        return Ok(rec);
    }
    let _ = store
        .mark_background_command_stopping(command_id, now_ms())
        .await;
    match state
        .machine_control
        .background_command(
            &rec.target_machine_id,
            Command::Stop {
                command_id: command_id.to_owned(),
                reason: reason.to_owned(),
            },
            STOP_RPC_TIMEOUT,
        )
        .await
    {
        Ok(Response::Stopped {
            cleanup_confirmed,
            terminal,
            ..
        }) => {
            if let Some(report) = terminal
                && let Some(updated) =
                    handle_terminal_report(state, &rec.target_machine_id, *report, false).await
            {
                withdraw_notice_with_reason(state, session_id, command_id, "stopped_by_caller")
                    .await;
                return Ok(updated);
            }
            if cleanup_confirmed {
                let _ = store
                    .confirm_background_command_cleanup(command_id, now_ms())
                    .await;
                withdraw_notice_with_reason(state, session_id, command_id, "stopped_by_caller")
                    .await;
            }
            Ok(store
                .background_command(session_id, command_id)
                .await
                .ok()
                .flatten()
                .unwrap_or(rec))
        }
        Ok(Response::Refused { code, message }) => Err(CommandError::Refused { code, message }),
        Err(BackgroundCommandRpcError::NotDispatched(code)) => Err(CommandError::Refused {
            code: code.clone(),
            message: format!("stop not dispatched: {code}"),
        }),
        Err(BackgroundCommandRpcError::Uncertain(_)) | Ok(_) => Err(CommandError::Uncertain {
            message: "stop outcome unconfirmed; reconciler will continue stopping".into(),
        }),
    }
}

/// Read output from a background command. When `withdraw_notice` is true
/// (`cowboy_execute` `commands.read`), observing a terminal command marks its
/// notice `consumed("result_read")` and withdraws any still-queued notice.
/// When `withdraw_notice` is false (`cowboy_read`), the call is strictly
/// read-only and side-effect-free.
pub async fn read_command(
    state: &Arc<AppState>,
    session_id: &str,
    command_id: &str,
    offset: u64,
    max_bytes: usize,
    wait_ms: u64,
    withdraw_notice: bool,
) -> Result<ReadResult, CommandError> {
    let Some(store) = state.store.as_ref() else {
        return Err(CommandError::Refused {
            code: "store_unavailable".into(),
            message: "durable store unavailable".into(),
        });
    };
    let wait_ms = if withdraw_notice {
        wait_ms.min(MAX_READ_WAIT_MS)
    } else {
        0
    };
    let (mut view, terminal) = fetch_command_output(
        store,
        &state.machine_control,
        session_id,
        command_id,
        offset,
        max_bytes,
        wait_ms,
    )
    .await?;
    if withdraw_notice {
        if let Some(report) = terminal
            && let Some(settled) =
                handle_terminal_report(state, &view.record.target_machine_id, *report, false).await
        {
            view.record = settled;
        }
        if view.record.state.is_terminal() {
            withdraw_notice_for_result_read(state, session_id, command_id).await;
        }
    }
    Ok(view)
}

async fn fetch_command_output(
    store: &crate::store::Store,
    machine_control: &crate::machine_control::MachineControl,
    session_id: &str,
    command_id: &str,
    offset: u64,
    max_bytes: usize,
    wait_ms: u64,
) -> Result<(ReadResult, Option<Box<TerminalReport>>), CommandError> {
    let Some(rec) = store
        .background_command(session_id, command_id)
        .await
        .map_err(|e| CommandError::Internal(format!("{e:#}")))?
    else {
        return Err(CommandError::Refused {
            code: "not_found".into(),
            message: format!("background command {command_id} not found in session"),
        });
    };

    let clamped_bytes = max_bytes.clamp(1, MAX_READ_BYTES);
    let rpc_timeout = Duration::from_millis(wait_ms + 10_000);
    let rpc = machine_control
        .background_command(
            &rec.target_machine_id,
            Command::Read {
                command_id: command_id.to_owned(),
                offset,
                max_bytes: clamped_bytes,
                wait_ms,
            },
            rpc_timeout,
        )
        .await;

    let (output, next_offset, total_bytes, truncated, output_evicted, terminal) = match rpc {
        Ok(Response::Read {
            output,
            next_offset,
            offset: base_offset,
            total_bytes,
            truncated,
            terminal,
            ..
        }) => {
            let next_offset =
                next_offset.unwrap_or_else(|| base_offset.saturating_add(output.len() as u64));
            (output, next_offset, total_bytes, truncated, false, terminal)
        }
        _ if rec.state.is_terminal() => {
            let preview = rec.output_preview.clone().unwrap_or_default();
            let start = usize::try_from(offset)
                .unwrap_or(preview.len())
                .min(preview.len());
            let mut slice_start = start;
            while slice_start < preview.len() && !preview.is_char_boundary(slice_start) {
                slice_start += 1;
            }
            let slice = sanitize_store_text(&preview[slice_start..], clamped_bytes);
            let next = u64::try_from(slice_start + slice.len()).unwrap_or(u64::MAX);
            let total = u64::try_from(rec.output_total_bytes.max(0)).unwrap_or(0);
            (slice, next, total, rec.output_truncated, true, None)
        }
        Ok(Response::Refused { code, message }) => {
            return Err(CommandError::Refused { code, message });
        }
        Err(BackgroundCommandRpcError::NotDispatched(code)) => {
            return Err(CommandError::Refused {
                code: code.clone(),
                message: format!("Target Machine unreachable: {code}"),
            });
        }
        _ => {
            return Err(read_reply_missing());
        }
    };

    Ok((
        ReadResult {
            record: rec,
            output,
            next_offset,
            total_bytes,
            truncated,
            output_evicted,
        },
        terminal,
    ))
}

// A lost read reply cannot imply an uncertain workspace mutation.
fn read_reply_missing() -> CommandError {
    CommandError::Refused {
        code: "read_timeout".into(),
        message: "reading background command output timed out".into(),
    }
}

#[cfg(test)]
#[test]
fn missing_command_read_reply_is_refused() {
    assert!(matches!(
        read_reply_missing(),
        CommandError::Refused { code, .. } if code == "read_timeout"
    ));
}

/// Handle an unsolicited `MachineEvent::BackgroundCommandTerminal` or a
/// terminal report returned by `Stop`/`Reconcile`. Verifies `source_machine_id`
/// owns the row before mutating Controller state.
pub async fn handle_terminal_report(
    state: &Arc<AppState>,
    source_machine_id: &str,
    report: TerminalReport,
    enqueue_notice: bool,
) -> Option<BackgroundCommandRecord> {
    let store = state.store.as_ref()?;
    let existing = store
        .background_command_by_id(&report.command_id)
        .await
        .ok()??;
    if existing.target_machine_id != source_machine_id {
        tracing::warn!(
            command_id = %report.command_id,
            expected_machine = %existing.target_machine_id,
            source_machine = %source_machine_id,
            "ignoring background command terminal report from mismatched Machine"
        );
        return None;
    }
    let was_terminal = existing.state.is_terminal();

    let end = rules::reported(&existing, report, enqueue_notice, now_ms());
    let notice = end.enqueue_notice;

    let _clear_order =
        crate::store::session_widgets::order::order_session_clear(&existing.session_id).await;
    let settled = store.settle_background_command(end).await.ok()??;

    if !was_terminal && notice {
        submit_bg_notice_if_enqueued(state, &settled).await;
    }
    leased::follow_soon(state, &settled.session_id, &settled.command_id);
    Some(settled)
}

/// Submit `bg-command-notice:<command_id>` to Hub if its durable notice row is
/// still unclaimed `enqueued`. A session with an actor queues it itself, see
/// [`leased`], and what is for a session that nobody has stays in the Store.
pub async fn submit_bg_notice_if_enqueued(state: &Arc<AppState>, record: &BackgroundCommandRecord) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    if !matches!(store.notices_tell_themselves().await, Ok(false)) {
        return;
    }
    let parent = &record.session_id;
    let completion_id = completion_id_for_bg_command(&record.command_id);
    let _commit_guard = state.hub.pending_commit_lock(parent).await;
    match state.hub.work_owner(parent) {
        WorkOwner::Hub => {}
        WorkOwner::Actor => return,
        WorkOwner::Nobody => {
            let mut kept = state.background_commands.kept.lock();
            return kept.push((parent.clone(), completion_id));
        }
    }
    let Ok(Some(notice)) = store
        .background_command_notice(parent, &completion_id)
        .await
    else {
        return;
    };
    if notice.state != NoticeDeliveryState::Enqueued || notice.dispatch_started_at_ms.is_some() {
        return;
    }
    if state
        .hub
        .session_info(parent)
        .is_none_or(|info| info.meta.closing)
    {
        let _ = store
            .mark_call_notice_unknown(parent, &completion_id, "parent_unavailable", None, now_ms())
            .await;
        return;
    }
    state.hub.submit_automatic(
        parent,
        notice.notice_text,
        completion_id,
        "background_command",
    );
}

/// Explicitly mark a terminal command's notice `consumed("result_read")` and
/// withdraw any untouched queued notice from Hub.
pub async fn withdraw_notice_for_result_read(
    state: &Arc<AppState>,
    session_id: &str,
    command_id: &str,
) {
    withdraw_notice_with_reason(state, session_id, command_id, "result_read").await;
}

/// Mark a terminal command's notice `consumed(reason)` and withdraw any
/// untouched queued notice from Hub.
pub async fn withdraw_notice_with_reason(
    state: &Arc<AppState>,
    session_id: &str,
    command_id: &str,
    reason: &str,
) {
    match state.hub.work_owner(session_id) {
        WorkOwner::Hub => {}
        WorkOwner::Actor => return leased::withdraw(state, session_id, command_id, reason).await,
        WorkOwner::Nobody => return,
    }
    let completion_id = completion_id_for_bg_command(command_id);
    let _commit_guard = state.hub.pending_commit_lock(session_id).await;
    if let Some(store) = state.store.as_ref() {
        let _ = store
            .mark_call_notice_consumed(session_id, &completion_id, reason, None, now_ms())
            .await;
    }
    state
        .hub
        .clear_all_notice_claims(session_id, &completion_id);
    let _ = state.hub.remove_queued_by_cmid(session_id, &completion_id);
}

/// Spawn best-effort `StopScope(Session)` after a session Clear commits.
pub fn on_session_cleared(state: &AppState, session_id: &str) {
    let Some(store) = state.store.clone() else {
        return;
    };
    let mc = Arc::clone(&state.machine_control);
    let session_id = session_id.to_owned();
    tokio::spawn(async move {
        let _ = stop_session_background_commands(&store, &mc, &session_id, "session_cleared").await;
    });
}

/// Stop every active/unconfirmed background command for `session_id` before
/// completing permanent session deletion (`execution/sessions.rs` & `session_trash.rs`).
pub async fn stop_for_session_delete(
    store: Option<&crate::store::Store>,
    machine_control: &crate::machine_control::MachineControl,
    coordinator: &Coordinator,
    session_id: &str,
) -> bool {
    let Some(store) = store else {
        return true;
    };
    let confirmed =
        stop_session_background_commands(store, machine_control, session_id, "session_deleted")
            .await;
    if confirmed {
        coordinator.clear_session_hint(session_id);
    }
    confirmed
}

/// Asynchronous permanent deletion for local-execution sessions that have
/// active or unconfirmed background commands (`docs/antigravity-d3-background-commands.md` §5.4).
pub fn delete_local_session_async(state: &Arc<AppState>, session_id: &str) -> Result<(), String> {
    state.supervisor.delete_session(session_id);
    state.hub.set_closing(session_id, true);
    let state = Arc::clone(state);
    let session_id = session_id.to_owned();
    tokio::spawn(async move {
        if stop_for_session_delete(
            state.store.as_ref(),
            &state.machine_control,
            &state.background_commands,
            &session_id,
        )
        .await
        {
            state.supervisor.delete_session(&session_id);
            state.hub.delete_session(&session_id);
            super::managed_calls::parent_deleted(&state, &session_id);
        } else if state
            .hub
            .ensure_resident(&session_id, "background_command_cleanup")
            .await
            .is_ok()
        {
            state.hub.set_status(
                &session_id,
                crate::core::Status::Crashed,
                Some(
                    "Background command stop is unconfirmed. The session is retained; retry deletion when the environment is reachable."
                        .into(),
                ),
            );
        }
        state.hub.set_closing(&session_id, false);
    });
    Ok(())
}

#[cfg(test)]
mod passive_read_tests;
