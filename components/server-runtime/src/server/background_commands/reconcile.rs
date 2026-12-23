//! Online reconciliation (30 s active sweep + 10 m full-manifest sweep +
//! reconnect sweep) and startup unsettled-notice recovery for background commands.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::{
    AppState, format_completion_notice, handle_terminal_report, now_ms,
    submit_bg_notice_if_enqueued,
};
use crate::machine_protocol::background_command::{Command, ReconcileEntry, Response};
use crate::server::managed_calls::{
    MAX_CONFLICT_RETRIES, Transition, transition_accepted_if, transition_unknown_if,
};
use crate::store::background_commands::{
    BackgroundCleanupState, BackgroundCommandRecord, BackgroundCommandState,
    SettleBackgroundCommand, completion_id_for_bg_command,
};
use crate::store::{CallNoticeDelivery, NoticeDeliveryState, NoticeEchoEvidence};

/// The session of a notice and its delivery ID.
type NoticeId = (String, String);

#[cfg(test)]
mod notice_tests;

const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
const FULL_MANIFEST_EVERY_TICKS: u64 = 20; // 20 * 30s = 10 minutes
const RECONCILE_RPC_TIMEOUT: Duration = Duration::from_secs(20);
const PURGE_RPC_TIMEOUT: Duration = Duration::from_secs(10);
const NOTICE_PAGE_SIZE: i64 = 200;
/// Purge confirmed terminal manifests on Target Machine once the 24h output
/// spool retention window has elapsed (matching Target GC's `OUTPUT_EVICT_AGE_MS`).
const TARGET_MANIFEST_PURGE_AGE_MS: i64 = 24 * 60 * 60 * 1000;
/// Purge confirmed terminal manifests earlier (1h) once their completion notice
/// is already settled (consumed/unknown/absent).
const CONSUMED_MANIFEST_PURGE_AGE_MS: i64 = 60 * 60 * 1000;

/// Spawn an immediate full-manifest reconcile pass when a Machine 57+ connects.
pub fn on_machine_connected(state: &Arc<AppState>, machine_id: String) {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        reconcile_machine(&state, &machine_id, true).await;
    });
}

/// Long-running Controller loop: recovers unsettled `background_command_notices`
/// on startup, reconciles all active/unconfirmed rows every 30 s, and sweeps
/// full Target Machine manifests (`include_all_manifests: true`) every 10 m.
pub async fn run_reconciler(state: Arc<AppState>, mut shutdown: watch::Receiver<bool>) {
    let mut waiting = recover_unsettled_notices(&state).await;
    let mut tick_count: u64 = 0;
    loop {
        tokio::select! {
            () = tokio::time::sleep(RECONCILE_INTERVAL) => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
        if *shutdown.borrow() {
            break;
        }
        waiting = retry_notices(&state, waiting).await;
        tick_count = tick_count.saturating_add(1);
        let include_all = tick_count.is_multiple_of(FULL_MANIFEST_EVERY_TICKS);
        let machines = state
            .machine_control
            .connected_background_command_machines();
        for machine_id in machines {
            reconcile_machine(&state, &machine_id, include_all).await;
        }
    }
}

/// Reconcile active/unconfirmed Controller rows against Target Machine state.
pub async fn reconcile_machine(
    state: &Arc<AppState>,
    machine_id: &str,
    include_all_manifests: bool,
) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(rows) = store
        .active_or_unconfirmed_background_commands_for_machine(machine_id)
        .await
    else {
        return;
    };
    let mut by_id: HashMap<String, BackgroundCommandRecord> = HashMap::new();
    let mut expected_ids = Vec::new();
    for row in rows {
        // Never tombstone a `starting` command whose detached `Start` RPC is still in flight.
        if row.state == BackgroundCommandState::Starting
            && state.background_commands.is_inflight(&row.command_id)
        {
            continue;
        }
        expected_ids.push(row.command_id.clone());
        by_id.insert(row.command_id.clone(), row);
    }
    if expected_ids.is_empty() && !include_all_manifests {
        return;
    }

    let Ok(Response::Reconciled {
        entries,
        all_manifests,
    }) = state
        .machine_control
        .background_command(
            machine_id,
            Command::Reconcile {
                expected_ids,
                include_all_manifests,
            },
            RECONCILE_RPC_TIMEOUT,
        )
        .await
    else {
        return;
    };

    let known_ids: HashSet<String> = by_id.keys().cloned().collect();
    for entry in entries.into_iter().chain(all_manifests) {
        apply_reconcile_entry(state, machine_id, &by_id, &known_ids, entry).await;
    }
}

async fn apply_reconcile_entry(
    state: &Arc<AppState>,
    machine_id: &str,
    by_id: &HashMap<String, BackgroundCommandRecord>,
    known_ids: &HashSet<String>,
    entry: ReconcileEntry,
) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let now = now_ms();
    match entry {
        ReconcileEntry::Running {
            command_id,
            started_at_ms,
            deadline_ms,
            ..
        } => {
            apply_running_entry(
                state,
                store,
                machine_id,
                by_id,
                known_ids,
                command_id,
                started_at_ms,
                deadline_ms,
                now,
            )
            .await;
        }
        ReconcileEntry::Terminal(report) => {
            apply_terminal_entry(state, store, machine_id, *report, now).await;
        }
        ReconcileEntry::NotFoundTombstoned { command_id } => {
            apply_tombstoned_entry(state, store, by_id, command_id, now).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn apply_running_entry(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    machine_id: &str,
    by_id: &HashMap<String, BackgroundCommandRecord>,
    known_ids: &HashSet<String>,
    command_id: String,
    started_at_ms: i64,
    deadline_ms: i64,
    now: i64,
) {
    if let Some(row) = by_id.get(&command_id) {
        match row.state {
            BackgroundCommandState::Starting => {
                let _ = store
                    .mark_background_command_running(&command_id, started_at_ms, deadline_ms, now)
                    .await;
            }
            BackgroundCommandState::Stopping => {
                let _ = state
                    .machine_control
                    .background_command(
                        machine_id,
                        Command::Stop {
                            command_id,
                            reason: "reconcile_stopping".into(),
                        },
                        PURGE_RPC_TIMEOUT,
                    )
                    .await;
            }
            _ => {}
        }
        return;
    }
    match store.background_command_by_id(&command_id).await {
        Ok(Some(row)) => {
            if row.target_machine_id != machine_id {
                tracing::warn!(
                    command_id = %command_id,
                    expected_machine = %row.target_machine_id,
                    source_machine = %machine_id,
                    "ignoring running reconcile entry from mismatched Machine"
                );
            } else if row.state.is_terminal()
                && let Ok(Response::Stopped {
                    cleanup_confirmed: true,
                    ..
                }) = state
                    .machine_control
                    .background_command(
                        machine_id,
                        Command::Stop {
                            command_id: command_id.clone(),
                            reason: "reconcile_terminal_row".into(),
                        },
                        PURGE_RPC_TIMEOUT,
                    )
                    .await
            {
                let _ = state
                    .machine_control
                    .background_command(
                        machine_id,
                        Command::Purge { command_id },
                        PURGE_RPC_TIMEOUT,
                    )
                    .await;
            }
        }
        Ok(None) if !known_ids.contains(&command_id) => {
            // Orphan running unit with no Controller row (e.g., deleted during rollback):
            // stop it and immediately purge its manifest.
            let _ = state
                .machine_control
                .background_command(
                    machine_id,
                    Command::Stop {
                        command_id: command_id.clone(),
                        reason: "orphan_unit".into(),
                    },
                    PURGE_RPC_TIMEOUT,
                )
                .await;
            let _ = state
                .machine_control
                .background_command(machine_id, Command::Purge { command_id }, PURGE_RPC_TIMEOUT)
                .await;
        }
        _ => {}
    }
}

async fn apply_terminal_entry(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    machine_id: &str,
    report: crate::machine_protocol::background_command::TerminalReport,
    now: i64,
) {
    let id = report.command_id.clone();
    match store.background_command_by_id(&id).await {
        Ok(Some(row)) => {
            if row.target_machine_id != machine_id {
                tracing::warn!(
                    command_id = %id,
                    expected_machine = %row.target_machine_id,
                    source_machine = %machine_id,
                    "ignoring terminal reconcile entry from mismatched Machine"
                );
            } else if row.state.is_terminal()
                && row.cleanup_state == BackgroundCleanupState::Confirmed
            {
                if should_purge_confirmed_terminal(store, &row, now).await {
                    let _ = state
                        .machine_control
                        .background_command(
                            machine_id,
                            Command::Purge { command_id: id },
                            PURGE_RPC_TIMEOUT,
                        )
                        .await;
                }
            } else {
                let _ = handle_terminal_report(state, machine_id, report, true).await;
            }
        }
        Ok(None) => {
            // Orphan terminal manifest with no Controller row: immediately Purge.
            let _ = state
                .machine_control
                .background_command(
                    machine_id,
                    Command::Purge { command_id: id },
                    PURGE_RPC_TIMEOUT,
                )
                .await;
        }
        Err(_) => {}
    }
}

async fn apply_tombstoned_entry(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    by_id: &HashMap<String, BackgroundCommandRecord>,
    command_id: String,
    now: i64,
) {
    let Some(row) = by_id.get(&command_id) else {
        return;
    };
    let terminal_state = if row.state == BackgroundCommandState::Starting {
        BackgroundCommandState::Failed
    } else {
        BackgroundCommandState::Interrupted
    };
    let reason = if row.state == BackgroundCommandState::Starting {
        "not_found_tombstoned"
    } else {
        "unit_missing_tombstoned"
    };
    let mut preview = row.clone();
    preview.state = terminal_state;
    preview.cleanup_state = BackgroundCleanupState::Confirmed;
    preview.reason = Some(reason.to_owned());
    preview.finished_at_ms = Some(now);
    let notice_text = format_completion_notice(&preview);
    if let Ok(Some(settled)) = store
        .settle_background_command(SettleBackgroundCommand {
            command_id,
            state: terminal_state,
            cleanup_state: BackgroundCleanupState::Confirmed,
            exit_code: None,
            reason: Some(reason.to_owned()),
            output_preview: None,
            output_total_bytes: row.output_total_bytes,
            output_truncated: row.output_truncated,
            finished_at_ms: now,
            now_ms: now,
            enqueue_notice: true,
            notice_text: Some(notice_text),
        })
        .await
    {
        submit_bg_notice_if_enqueued(state, &settled).await;
    }
}

async fn should_purge_confirmed_terminal(
    store: &crate::store::Store,
    row: &BackgroundCommandRecord,
    now: i64,
) -> bool {
    let age_ms = now.saturating_sub(row.finished_at_ms.unwrap_or(row.updated_at_ms));
    if age_ms >= TARGET_MANIFEST_PURGE_AGE_MS {
        return true;
    }
    if age_ms < CONSUMED_MANIFEST_PURGE_AGE_MS {
        return false;
    }
    let cid = completion_id_for_bg_command(&row.command_id);
    match store.background_command_notice(&row.session_id, &cid).await {
        Ok(None) => true,
        Ok(Some(notice)) => notice.state != NoticeDeliveryState::Enqueued,
        Err(_) => false,
    }
}

/// Recover unsettled `background_command_notices` on Controller startup
/// (including roll-forward adoption of already-echoed `bg-command-notice:*`).
/// Returns the notices to try again, each of them logged once.
async fn recover_unsettled_notices(state: &Arc<AppState>) -> Vec<NoticeId> {
    let mut waiting = Vec::new();
    let Some(store) = state.store.as_ref() else {
        return waiting;
    };
    if let Ok(active_sessions) = store
        .active_or_unconfirmed_background_command_sessions()
        .await
    {
        for session_id in active_sessions {
            state.background_commands.note_session_active(&session_id);
        }
    }
    let mut cursor: Option<(i64, String)> = None;
    loop {
        let after = cursor.as_ref().map(|(ts, id)| (*ts, id.as_str()));
        let Ok(page) = store
            .unsettled_background_command_notices_page(after, NOTICE_PAGE_SIZE)
            .await
        else {
            return waiting;
        };
        let len = page.len();
        if let Some(last) = page.last() {
            cursor = Some((last.created_at_ms, last.completion_id.clone()));
        }
        for notice in page {
            let id = (notice.parent_session_id, notice.completion_id);
            if let Err(error) = reconcile_one_bg_notice(state, store, &id).await {
                tracing::warn!(
                    parent = %id.0,
                    completion_id = %id.1,
                    error = format!("{error:#}"),
                    "background command notice cannot be settled yet; trying again until it can"
                );
                waiting.push(id);
            }
        }
        if i64::try_from(len).unwrap_or(0) < NOTICE_PAGE_SIZE {
            break;
        }
    }
    waiting
}

/// Settle the notices that the start could not, because their session or the
/// Store could not be read or written then. Returns those still left.
async fn retry_notices(state: &Arc<AppState>, waiting: Vec<NoticeId>) -> Vec<NoticeId> {
    let Some(store) = state.store.as_ref() else {
        return waiting;
    };
    let mut left = Vec::new();
    for id in waiting {
        if reconcile_one_bg_notice(state, store, &id).await.is_err() {
            left.push(id);
        }
    }
    left
}

/// Settle one notice of an earlier Controller by what its session shows, unless
/// this Controller is delivering or withdrawing it. An error: try again.
async fn reconcile_one_bg_notice(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    (parent, cid): &NoticeId,
) -> anyhow::Result<()> {
    for _ in 0..MAX_CONFLICT_RETRIES {
        if state.hub.is_notice_withdrawing(parent, cid) || state.hub.is_notice_claiming(parent, cid)
        {
            return Ok(());
        }
        let Some(notice) = store
            .call_notice_by_parent_completion_id(parent, cid)
            .await?
        else {
            return Ok(());
        };
        if notice.state == NoticeDeliveryState::Consumed {
            return Ok(());
        }
        let evidence = store.call_notice_echo_outcome(parent, cid).await?;
        match settle_bg_notice(state, store, &notice, evidence).await? {
            Transition::Done => return Ok(()),
            Transition::Retry => anyhow::bail!("the notice could not be written"),
            Transition::Conflict => {}
        }
    }
    anyhow::bail!("the notice keeps changing")
}

async fn settle_bg_notice(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    notice: &CallNoticeDelivery,
    evidence: NoticeEchoEvidence,
) -> anyhow::Result<Transition> {
    let (hub, now) = (&state.hub, now_ms());
    let (parent, cid) = (&notice.parent_session_id, &notice.completion_id);
    let enqueued = notice.state == NoticeDeliveryState::Enqueued;
    let settled = notice.state == NoticeDeliveryState::Unknown;
    let (reason, echo_seq, drop_copy) = match evidence {
        NoticeEchoEvidence::Echoed {
            echo_seq,
            turn_completed: Some(true),
            ..
        } => {
            store
                .mark_call_notice_consumed(parent, cid, "turn_completed", Some(echo_seq), now)
                .await?;
            let _ = hub.remove_queued_by_cmid(parent, cid);
            return Ok(Transition::Done);
        }
        NoticeEchoEvidence::Echoed {
            turn_completed: Some(false),
            ..
        }
        | NoticeEchoEvidence::Echoed {
            superseded_by_user_turn: true,
            ..
        } if settled => {
            let _ = hub.remove_queued_by_cmid(parent, cid);
            return Ok(Transition::Done);
        }
        _ if settled => return Ok(Transition::Done),
        NoticeEchoEvidence::Echoed {
            echo_seq,
            turn_completed: Some(false),
            ..
        } => ("turn_not_completed", Some(echo_seq), true),
        NoticeEchoEvidence::Echoed {
            echo_seq,
            superseded_by_user_turn: true,
            ..
        } => ("superseded_by_user_turn", Some(echo_seq), true),
        NoticeEchoEvidence::Echoed { echo_seq, .. } => {
            return Ok(if enqueued {
                transition_accepted_if(hub, store, notice, echo_seq, now).await
            } else {
                Transition::Done
            });
        }
        NoticeEchoEvidence::Unclear if enqueued => ("dispatch_unconfirmed", None, true),
        NoticeEchoEvidence::Unclear => return Ok(Transition::Done),
        NoticeEchoEvidence::Absent if !enqueued => ("transcript_cleared", notice.echo_seq, false),
        NoticeEchoEvidence::Absent if notice.dispatch_started_at_ms.is_some() => {
            ("dispatch_unconfirmed", None, false)
        }
        NoticeEchoEvidence::Absent => {
            if hub.has_queued_cmid(parent, cid) {
                let _ = hub.wake_queued_call_notice(parent, cid);
            } else if let Some(record) = store.background_command(parent, &notice.call_id).await? {
                submit_bg_notice_if_enqueued(state, &record).await;
            }
            return Ok(Transition::Done);
        }
    };
    Ok(transition_unknown_if(hub, store, notice, reason, echo_seq, now, drop_copy).await)
}
