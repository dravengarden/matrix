//! Live TurnEnd settlement watcher, startup & periodic reconciler, and
//! non-circular confirmed cleanup for Swarm workers.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::acp::AgentCommand;
use crate::agent_model::{Event, Status};
use crate::core::Outbound;
use crate::store::NoticeDeliveryState;
use crate::store::subagents::{
    SettleSubagentTurn, SubagentCleanupState, SubagentSessionRecord, SubagentState,
    SubagentTurnState, completion_id_for_subagent_turn,
};
use cowboy::model::Envelope;

use super::super::provider_accounts::child_cleanup;
use super::super::startup_tasks::cut_off_may_be_withdrawn;
use super::super::{AppState, RUNTIME_SNAPSHOT_SETTLEMENT_SECONDS};
use super::{
    emit_parent_subagent_update, format_subagent_notice, now_ms, submit_subagent_notice_if_enqueued,
};

const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
const STALE_STARTING_AGE_MS: i64 = 90_000;
const STALE_RUNNING_NO_PROGRESS_MS: i64 = 10 * 60 * 1000;
const NOTICE_PAGE_SIZE: i64 = 100;
const HISTORY_STORE_PAGE_SIZE: usize = 256;
const MAX_HISTORY_STORE_PAGES: usize = 32;

/// Main Controller background task for Swarm workers:
/// 1. Subscribes to Hub `TurnEnd` & mode-change events for immediate settlement.
/// 2. Recovers unsettled `subagent_notices` on boot and every 30 s.
/// 3. Reconciles `starting`, `running`, `stopping`, and unconfirmed `killed` rows.
pub async fn run_reconciler(state: Arc<AppState>, mut shutdown: watch::Receiver<bool>) {
    let watcher_state = Arc::clone(&state);
    let mut watcher_shutdown = shutdown.clone();
    let watcher = tokio::spawn(async move {
        let mut events = watcher_state.hub.subscribe();
        loop {
            tokio::select! {
                _ = watcher_shutdown.changed() => {
                    if *watcher_shutdown.borrow() {
                        return;
                    }
                }
                recv = events.recv() => {
                    match recv {
                        Ok(frame) => match frame.outbound() {
                            Outbound::Event { envelope }
                                if matches!(envelope.event, Event::TurnEnd { .. }) =>
                            {
                                let session_id = envelope.session_id.clone();
                                let stop_reason = match &envelope.event {
                                    Event::TurnEnd { stop_reason, .. } => stop_reason.clone(),
                                    _ => String::new(),
                                };
                                if watcher_state.hub.is_subagent_child(&session_id) {
                                    let st = Arc::clone(&watcher_state);
                                    let seq = envelope.seq;
                                    tokio::spawn(async move {
                                        on_child_turn_end(
                                            &st,
                                            &session_id,
                                            &stop_reason,
                                            Some(seq),
                                            None,
                                        )
                                        .await;
                                    });
                                }
                            }
                            Outbound::Event { envelope }
                                if matches!(envelope.event, Event::Lifecycle { status: Status::Busy, .. })
                                    && watcher_state.hub.is_subagent_child(&envelope.session_id) =>
                            {
                                let st = Arc::clone(&watcher_state);
                                let child = envelope.session_id.clone();
                                tokio::spawn(async move { on_child_turn_started(&st, &child).await; });
                            }
                            Outbound::ConfigOptions { session_id, .. }
                                if super::confirmed_session_mode(
                                    &watcher_state.hub,
                                    session_id,
                                )
                                .is_some_and(|m| m.eq_ignore_ascii_case("plan")) =>
                            {
                                let st = Arc::clone(&watcher_state);
                                let pid = session_id.clone();
                                tokio::spawn(async move {
                                    super::stop_write_subagents_on_plan_mode(&st, &pid).await;
                                });
                            }
                            _ => {}
                        },
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    }
                }
            }
        }
    });

    // Initial startup pass.
    reconcile_once(&state).await;

    let mut ticker = tokio::time::interval(RECONCILE_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            _ = ticker.tick() => {
                if reconcile_once(&state).await {
                    ticker.reset_after(Duration::from_secs(RUNTIME_SNAPSHOT_SETTLEMENT_SECONDS));
                }
            }
        }
    }
    watcher.abort();
}

async fn on_child_turn_started(state: &Arc<AppState>, child: &str) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(Some(rec)) = store.subagent_session_by_child(child).await else {
        return;
    };
    if rec.state != SubagentState::Running {
        return;
    }
    emit_parent_subagent_update(state, &rec, None).await;
    if rec.enable_write_tools
        && super::confirmed_session_mode(&state.hub, &rec.parent_session_id)
            .is_some_and(|mode| mode.eq_ignore_ascii_case("plan"))
    {
        super::stop_write_subagents_on_plan_mode(state, &rec.parent_session_id).await;
    }
}

/// Whether an interrupted child has to be looked at again soon.
async fn reconcile_once(state: &Arc<AppState>) -> bool {
    recover_unsettled_notices(state).await;
    let Some(store) = state.store.as_ref() else {
        return false;
    };
    let Ok(rows) = store.non_terminal_or_unconfirmed_subagents().await else {
        return false;
    };
    let mut waits = false;
    let now = now_ms();
    for rec in rows {
        if state
            .hub
            .has_subagent_start_in_flight(&rec.child_session_id)
        {
            continue;
        }
        match rec.state {
            SubagentState::Starting => {
                if now.saturating_sub(rec.updated_at_ms) >= STALE_STARTING_AGE_MS {
                    cleanup_failed_start(
                        state,
                        &rec.subagent_id,
                        &rec.child_session_id,
                        "subagent startup timed out or interrupted before launch",
                    )
                    .await;
                }
            }
            SubagentState::Running => {
                // Its worker may still report how the turn ended.
                if cut_off_may_be_withdrawn(state, &rec.child_session_id) {
                    waits = true;
                    continue;
                }
                if let Ok(Some(turn)) = store
                    .subagent_turn(&rec.subagent_id, rec.active_turn_seq)
                    .await
                    && matches!(turn.cancel_state.as_deref(), Some("requested" | "queued"))
                    && let (Some(target), Some(operation)) =
                        (turn.stop_target(), turn.cancel_operation_id)
                {
                    let st = Arc::clone(state);
                    let row = rec.clone();
                    tokio::spawn(async move {
                        let _ = super::cancel::dispatch(&st, &row, &target, &operation).await;
                    });
                }
                reconcile_running_subagent(state, &rec, now).await;
            }
            SubagentState::Stopping => {
                cleanup_stopping_subagent(state, &rec).await;
            }
            SubagentState::Killed if rec.cleanup_state != SubagentCleanupState::Confirmed => {
                cleanup_stopping_subagent(state, &rec).await;
            }
            SubagentState::Failed if rec.cleanup_state != SubagentCleanupState::Confirmed => {
                cleanup_failed_start(
                    state,
                    &rec.subagent_id,
                    &rec.child_session_id,
                    rec.last_error.as_deref().unwrap_or("subagent failed"),
                )
                .await;
            }
            SubagentState::Idle | SubagentState::Failed | SubagentState::Killed => {}
        }
    }
    waits
}

async fn reconcile_running_subagent(state: &Arc<AppState>, rec: &SubagentSessionRecord, now: i64) {
    if state
        .hub
        .session_has_pending_prompt_or_queue(&rec.child_session_id)
    {
        return;
    }
    let child_status = state
        .hub
        .session_info(&rec.child_session_id)
        .map(|info| info.meta.status);
    match child_status {
        Some(Status::Running) => {
            let history = load_child_history_for_turn(
                state,
                &rec.child_session_id,
                &rec.subagent_id,
                rec.active_turn_seq,
            )
            .await;
            if let Some((stop_reason, seq)) =
                turn_end_for_active_turn(&history, &rec.subagent_id, rec.active_turn_seq)
            {
                on_child_turn_end(
                    state,
                    &rec.child_session_id,
                    &stop_reason,
                    Some(seq),
                    Some(rec.active_turn_seq),
                )
                .await;
            } else if now.saturating_sub(rec.updated_at_ms) >= STALE_RUNNING_NO_PROGRESS_MS {
                on_child_turn_end(
                    state,
                    &rec.child_session_id,
                    "lost",
                    None,
                    Some(rec.active_turn_seq),
                )
                .await;
            }
        }
        Some(Status::Exited) => {
            let history = load_child_history_for_turn(
                state,
                &rec.child_session_id,
                &rec.subagent_id,
                rec.active_turn_seq,
            )
            .await;
            if let Some((stop_reason, seq)) =
                turn_end_for_active_turn(&history, &rec.subagent_id, rec.active_turn_seq)
            {
                on_child_turn_end(
                    state,
                    &rec.child_session_id,
                    &stop_reason,
                    Some(seq),
                    Some(rec.active_turn_seq),
                )
                .await;
            } else {
                on_child_turn_end(
                    state,
                    &rec.child_session_id,
                    "exited",
                    None,
                    Some(rec.active_turn_seq),
                )
                .await;
            }
        }
        Some(Status::Crashed | Status::Interrupted) => {
            on_child_turn_end(
                state,
                &rec.child_session_id,
                "crashed",
                None,
                Some(rec.active_turn_seq),
            )
            .await;
        }
        None => {
            on_child_turn_end(
                state,
                &rec.child_session_id,
                "missing",
                None,
                Some(rec.active_turn_seq),
            )
            .await;
        }
        Some(Status::Starting | Status::Busy) => {}
    }
}

/// Settle a running Swarm worker turn on `TurnEnd` or unexpected child failure.
/// When `expected_turn_seq` is `Some`, refuses to settle if a newer turn has
/// started since the caller gathered its evidence.
pub async fn on_child_turn_end(
    state: &Arc<AppState>,
    child_session_id: &str,
    stop_reason: &str,
    terminal_seq: Option<u64>,
    expected_turn_seq: Option<i64>,
) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(Some(rec)) = store.subagent_session_by_child(child_session_id).await else {
        return;
    };
    if rec.state != SubagentState::Running {
        return;
    }
    if expected_turn_seq.is_some_and(|exp| exp != rec.active_turn_seq) {
        return;
    }
    let report = extract_latest_assistant_reply(state, child_session_id).await;
    let (next_state, turn_state, error) = match stop_reason {
        "end_turn" | "EndTurn" | "max_tokens" | "MaxTokens" => {
            (SubagentState::Idle, SubagentTurnState::Completed, None)
        }
        "cancelled" | "Cancelled" => (SubagentState::Idle, SubagentTurnState::Stopped, None),
        other => (
            SubagentState::Failed,
            SubagentTurnState::Failed,
            Some(format!("subagent turn ended with {other}")),
        ),
    };
    let notice_text = format_subagent_notice(
        &rec,
        rec.active_turn_seq,
        turn_state,
        report.as_deref(),
        error.as_deref(),
    );
    let parent_clear_gen = store
        .session_widget_generation(&rec.parent_session_id)
        .await
        .unwrap_or(0);
    let Ok(Some(settled)) = store
        .settle_subagent_turn(SettleSubagentTurn {
            subagent_id: rec.subagent_id.clone(),
            expected_turn_seq: rec.active_turn_seq,
            next_session_state: next_state,
            turn_state,
            report,
            error,
            notice_text: Some(notice_text),
            current_parent_clear_generation: parent_clear_gen,
            now_ms: now_ms(),
        })
        .await
    else {
        return;
    };
    emit_parent_subagent_update(state, &settled, terminal_seq).await;
    let cid = completion_id_for_subagent_turn(&settled.subagent_id, settled.active_turn_seq);
    submit_subagent_notice_if_enqueued(state, &settled.parent_session_id, &cid).await;
    if settled.state == SubagentState::Failed {
        let st = Arc::clone(state);
        let sub_id = settled.subagent_id.clone();
        let child_id = settled.child_session_id.clone();
        let err = settled
            .last_error
            .clone()
            .unwrap_or_else(|| "subagent turn failed".to_owned());
        tokio::spawn(async move {
            cleanup_failed_start(&st, &sub_id, &child_id, &err).await;
        });
    }
}

async fn load_child_recent_history(state: &AppState, child_session_id: &str) -> Vec<Envelope> {
    if let Some((evs, _, _)) = state.hub.history_page(child_session_id, u64::MAX)
        && !evs.is_empty()
    {
        return evs;
    }
    if let Some(store) = state.store.as_ref()
        && let Ok((evs, _, _)) = store
            .history_page(child_session_id, u64::MAX, HISTORY_STORE_PAGE_SIZE)
            .await
    {
        return evs;
    }
    Vec::new()
}

/// Page backward through Hub and durable Store history until the active turn's
/// `subagent-turn:<id>:<seq>` marker is found or history is exhausted, so turns
/// longer than the 64-event in-memory Hub page settle accurately.
async fn load_child_history_for_turn(
    state: &AppState,
    child_session_id: &str,
    subagent_id: &str,
    active_turn_seq: i64,
) -> Vec<Envelope> {
    let expected_cmid = format!("subagent-turn:{subagent_id}:{active_turn_seq}");
    let mut by_seq = std::collections::BTreeMap::<u64, Envelope>::new();
    let mut next_before = u64::MAX;
    if let Some((hub_evs, _, _)) = state.hub.history_page(child_session_id, u64::MAX) {
        if let Some(first) = hub_evs.first() {
            next_before = first.seq;
        }
        for env in hub_evs {
            by_seq.insert(env.seq, env);
        }
        if by_seq
            .values()
            .any(|env| env.cmid.as_deref() == Some(expected_cmid.as_str()))
        {
            return by_seq.into_values().collect();
        }
    }
    if let Some(store) = state.store.as_ref() {
        let mut cursor = next_before;
        for _ in 0..MAX_HISTORY_STORE_PAGES {
            let Ok((page, oldest_seq, has_more)) = store
                .history_page(child_session_id, cursor, HISTORY_STORE_PAGE_SIZE)
                .await
            else {
                break;
            };
            if page.is_empty() {
                break;
            }
            for env in page {
                by_seq.entry(env.seq).or_insert(env);
            }
            if by_seq
                .values()
                .any(|env| env.cmid.as_deref() == Some(expected_cmid.as_str()))
            {
                break;
            }
            if !has_more {
                break;
            }
            let Some(next) = oldest_seq else {
                break;
            };
            if next >= cursor {
                break;
            }
            cursor = next;
        }
    }
    by_seq.into_values().collect()
}

/// Inspect persisted child transcript events to determine whether `active_turn_seq`
/// already emitted a `TurnEnd` whose live callback was missed (e.g. across restart).
fn turn_end_for_active_turn(
    history: &[Envelope],
    subagent_id: &str,
    active_turn_seq: i64,
) -> Option<(String, u64)> {
    let expected_cmid = format!("subagent-turn:{subagent_id}:{active_turn_seq}");
    if let Some(prompt_idx) = history
        .iter()
        .rposition(|env| env.cmid.as_deref() == Some(expected_cmid.as_str()))
    {
        return history[prompt_idx + 1..].iter().rev().find_map(|env| {
            if let Event::TurnEnd { stop_reason, .. } = &env.event {
                Some((stop_reason.clone(), env.seq))
            } else {
                None
            }
        });
    }
    // Fallback when an adapter did not echo `cmid` on `user_message_chunk`:
    // require at least `active_turn_seq` TurnEnds AND a TurnEnd after the final user prompt.
    let mut turn_ends = 0_i64;
    let mut last_turn_end: Option<(String, u64)> = None;
    let mut saw_user_after_turn_end = false;
    for env in history {
        match &env.event {
            Event::TurnEnd { stop_reason, .. } => {
                turn_ends += 1;
                last_turn_end = Some((stop_reason.clone(), env.seq));
                saw_user_after_turn_end = false;
            }
            Event::Update { update }
                if update.get("sessionUpdate").and_then(|v| v.as_str())
                    == Some("user_message_chunk") =>
            {
                saw_user_after_turn_end = true;
            }
            _ => {}
        }
    }
    if !saw_user_after_turn_end && turn_ends >= active_turn_seq {
        last_turn_end
    } else {
        None
    }
}

async fn extract_latest_assistant_reply(
    state: &AppState,
    child_session_id: &str,
) -> Option<String> {
    let history = load_child_recent_history(state, child_session_id).await;
    let mut chunks = Vec::new();
    for env in history.into_iter().rev() {
        match env.event {
            Event::Update { update } => {
                let kind = update.get("sessionUpdate").and_then(|v| v.as_str());
                if kind == Some("user_message_chunk") {
                    break;
                }
                if kind == Some("agent_message_chunk")
                    && let Some(text) = update
                        .get("content")
                        .and_then(|c| c.get("text"))
                        .and_then(|t| t.as_str())
                {
                    chunks.push(text.to_owned());
                }
            }
            Event::TurnEnd { .. } if !chunks.is_empty() => {
                break;
            }
            _ => {}
        }
    }
    if chunks.is_empty() {
        return None;
    }
    chunks.reverse();
    let joined = chunks.concat();
    let trimmed = joined.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Non-circular cleanup for a `stopping` Swarm worker:
/// confirms (a) Machine `Close`/`AbandonPreparation` receipt AND (b) durable
/// child deletion (`deleted_at`) before marking `killed` + `confirmed`.
pub async fn cleanup_stopping_subagent(state: &Arc<AppState>, rec: &SubagentSessionRecord) {
    if state
        .hub
        .has_subagent_start_in_flight(&rec.child_session_id)
    {
        return;
    }
    let _ = state
        .supervisor
        .send(&rec.child_session_id, AgentCommand::Cancel);
    let confirmed = child_cleanup::close_and_delete(&state.accounts, &rec.child_session_id).await;
    if !confirmed {
        return;
    }
    let Some(store) = state.store.as_ref() else {
        return;
    };
    if let Ok(Some(killed)) = store
        .confirm_subagent_killed(&rec.subagent_id, now_ms())
        .await
    {
        emit_parent_subagent_update(state, &killed, None).await;
    }
}

/// Cleanup invoked by `start_subagent` itself while holding its own start lease
/// (either preparation failed or a concurrent kill/Clear aborted the start).
pub async fn cleanup_aborted_start(
    state: &Arc<AppState>,
    subagent_id: &str,
    child_session_id: &str,
    error: &str,
) {
    let _ = state
        .supervisor
        .send(child_session_id, AgentCommand::Cancel);
    let confirmed = child_cleanup::close_and_delete(&state.accounts, child_session_id).await;
    let Some(store) = state.store.as_ref() else {
        return;
    };
    if !confirmed {
        return;
    }
    let is_stopping = store
        .subagent_session_by_child(child_session_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|rec| matches!(rec.state, SubagentState::Stopping | SubagentState::Killed));
    let updated = if is_stopping {
        store.confirm_subagent_killed(subagent_id, now_ms()).await
    } else {
        store
            .mark_subagent_failed_confirmed(subagent_id, error, now_ms())
            .await
    };
    if let Ok(Some(row)) = updated {
        emit_parent_subagent_update(state, &row, None).await;
    }
}

/// Cleanup after a failed worker start or failed turn when no start lease is held.
pub async fn cleanup_failed_start(
    state: &Arc<AppState>,
    subagent_id: &str,
    child_session_id: &str,
    error: &str,
) {
    if state.hub.has_subagent_start_in_flight(child_session_id) {
        return;
    }
    let confirmed = child_cleanup::close_and_delete(&state.accounts, child_session_id).await;
    let Some(store) = state.store.as_ref() else {
        return;
    };
    if confirmed
        && let Ok(Some(failed)) = store
            .mark_subagent_failed_confirmed(subagent_id, error, now_ms())
            .await
    {
        emit_parent_subagent_update(state, &failed, None).await;
    }
}

/// Recover unsettled `subagent_notices` on startup and every reconcile tick.
pub async fn recover_unsettled_notices(state: &Arc<AppState>) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let mut after: Option<(i64, String)> = None;
    loop {
        let cursor = after.as_ref().map(|(ts, cid)| (*ts, cid.as_str()));
        let Ok(page) = store
            .unsettled_subagent_notices_page(cursor, NOTICE_PAGE_SIZE)
            .await
        else {
            return;
        };
        if page.is_empty() {
            return;
        }
        for notice in &page {
            if notice.state == NoticeDeliveryState::Enqueued
                && notice.dispatch_started_at_ms.is_none()
            {
                submit_subagent_notice_if_enqueued(
                    state,
                    &notice.parent_session_id,
                    &notice.completion_id,
                )
                .await;
            }
        }
        if let Some(last) = page.last() {
            after = Some((last.created_at_ms, last.completion_id.clone()));
        }
        if (page.len() as i64) < NOTICE_PAGE_SIZE {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
    use crate::server::peer_notices::tests::fixture;
    use crate::store::subagents::{
        AdmitSubagentStart, AdmitSubagentStartOutcome, SubagentWorkspaceMode,
    };
    use serde_json::json;

    fn user_chunk(seq: u64, cmid: Option<&str>) -> Envelope {
        Envelope {
            session_id: "child-1".to_owned(),
            seq,
            cmid: cmid.map(str::to_owned),
            event: Event::Update {
                update: json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": { "type": "text", "text": "task" }
                }),
            },
        }
    }

    fn turn_end(seq: u64, reason: &str) -> Envelope {
        Envelope {
            session_id: "child-1".to_owned(),
            seq,
            cmid: None,
            event: Event::TurnEnd {
                stop_reason: reason.to_owned(),
                usage: None,
            },
        }
    }

    #[test]
    fn turn_end_for_active_turn_detects_completed_and_incomplete_turns() {
        let sub = "sub-0001";
        let turn1_done = vec![
            user_chunk(1, Some("subagent-turn:sub-0001:1")),
            turn_end(2, "EndTurn"),
        ];
        assert_eq!(
            turn_end_for_active_turn(&turn1_done, sub, 1),
            Some(("EndTurn".to_owned(), 2))
        );
        // Turn 2 started and exited without TurnEnd -> must return None (so Exited marks failed).
        let turn2_lost = vec![
            user_chunk(1, Some("subagent-turn:sub-0001:1")),
            turn_end(2, "EndTurn"),
            user_chunk(3, Some("subagent-turn:sub-0001:2")),
        ];
        assert_eq!(turn_end_for_active_turn(&turn2_lost, sub, 2), None);
        // Turn 2 completed before restart -> returns EndTurn so Exited settles to Idle cleanly!
        let mut turn2_done = turn2_lost;
        turn2_done.push(turn_end(4, "EndTurn"));
        // Turn 2 with > 64 events (e.g., 100 chunks) still finds cmid + TurnEnd cleanly.
        let mut long_turn2 = vec![
            user_chunk(1, Some("subagent-turn:sub-0001:1")),
            turn_end(2, "EndTurn"),
            user_chunk(3, Some("subagent-turn:sub-0001:2")),
        ];
        for seq in 4..104 {
            long_turn2.push(Envelope {
                session_id: "child-1".to_owned(),
                seq,
                cmid: None,
                event: Event::Update {
                    update: json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "chunk" }
                    }),
                },
            });
        }
        long_turn2.push(turn_end(104, "EndTurn"));
        assert_eq!(
            turn_end_for_active_turn(&long_turn2, sub, 2),
            Some(("EndTurn".to_owned(), 104))
        );
    }

    /// Its child finished while no Controller ran, and is interrupted until its
    /// Machine, which has just connected, repeats the end of the turn.
    async fn cut_off_child(provider: &str) -> Fixture {
        let fixture = fixture().await;
        fixture.add("parent", "codex", false).await;
        fixture.add("child", provider, false).await;
        let machine = machine_of_child(&fixture);
        let store = fixture.state.store.clone().unwrap();
        let start = AdmitSubagentStart {
            subagent_id: "sub-00000001".into(),
            parent_session_id: "parent".into(),
            child_session_id: "child".into(),
            operation_id: "start".into(),
            args_hash: "args".into(),
            owner_user_id: OWNER_ID.into(),
            provider_account_id: String::new(),
            runtime_machine_id: machine.clone(),
            target_machine_id: machine.clone(),
            type_name: "research".into(),
            role: "Inspect".into(),
            workspace_mode: SubagentWorkspaceMode::Branch,
            model: None,
            enable_write_tools: false,
            enable_mcp_tools: false,
            prompt_preview: "First".into(),
            clear_generation: 0,
            now_ms: 2,
        };
        let admitted = store.admit_subagent_start(start).await.unwrap();
        assert!(matches!(admitted, AdmitSubagentStartOutcome::Admitted(_)));
        let running = store.mark_subagent_running("sub-00000001", 1, None, None, 6);
        running.await.unwrap().unwrap();
        let (tx, _commands) = tokio::sync::mpsc::unbounded_channel();
        fixture
            .state
            .machine_control
            .install(machine, "epoch".into(), true, 70, tx);
        let hub = &fixture.state.hub;
        let echo = user_chunk(0, None).event;
        hub.push_tagged("child", echo, Some("subagent-turn:sub-00000001:1".into()));
        let cut_off = Some(crate::core::RESTART_DETAIL.to_owned());
        hub.set_status("child", Status::Interrupted, cut_off);
        fixture
    }

    fn machine_of_child(fixture: &Fixture) -> String {
        let child = fixture.state.hub.session_info("child").unwrap();
        child.meta.machine_id
    }

    /// The state of the subagent and how many notices its parent got.
    async fn told(fixture: &Fixture) -> (SubagentState, usize) {
        let store = fixture.state.store.as_ref().unwrap();
        let row = store.subagent_session_by_child("child").await.unwrap();
        let notices = store.unsettled_subagent_notices_page(None, 100).await;
        (row.unwrap().state, notices.unwrap().len())
    }

    #[tokio::test]
    async fn a_child_whose_end_is_still_repeated_does_not_fail() {
        for provider in ["codex", "claude-code"] {
            let fixture = cut_off_child(provider).await;
            assert!(reconcile_once(&fixture.state).await, "{provider}");
            assert_eq!(told(&fixture).await, (SubagentState::Running, 0));
            fixture
                .state
                .hub
                .push("child", turn_end(0, "end_turn").event);
            let end = on_child_turn_end(&fixture.state, "child", "end_turn", None, None);
            end.await;
            assert_eq!(told(&fixture).await, (SubagentState::Idle, 1));
            assert!(!reconcile_once(&fixture.state).await);
            assert_eq!(told(&fixture).await, (SubagentState::Idle, 1));
        }
    }

    #[tokio::test]
    async fn a_child_that_was_cut_off_fails_once_its_machine_had_its_time() {
        for provider in ["codex", "claude-code"] {
            let fixture = cut_off_child(provider).await;
            let settled = Duration::from_secs(RUNTIME_SNAPSHOT_SETTLEMENT_SECONDS);
            fixture
                .state
                .machine_control
                .age_connection(&machine_of_child(&fixture), settled);
            for _ in 0..2 {
                assert!(!reconcile_once(&fixture.state).await);
                let (state, notices) = told(&fixture).await;
                assert_ne!(state, SubagentState::Running, "{provider}");
                assert_eq!(notices, 1, "{provider}");
            }
        }
    }

    /// Its tools can be on another Machine, which says nothing about its worker.
    #[tokio::test]
    async fn a_child_is_not_over_while_the_machine_of_its_worker_is_away() {
        let fixture = cut_off_child("codex").await;
        let store = fixture.state.store.as_ref().unwrap();
        let stopping = store.mark_subagent_stopping("parent", "sub-00000001", 7);
        stopping.await.unwrap();
        let row = async || store.subagent_session_by_child("child").await;
        let waiting = row().await.unwrap().unwrap();
        cleanup_stopping_subagent(&fixture.state, &waiting).await;
        let state = row().await.unwrap().unwrap().state;
        assert_eq!(state, SubagentState::Stopping);
        assert!(fixture.state.hub.session_info("child").is_some());
    }

    #[tokio::test]
    async fn any_other_interruption_fails_the_child_at_once() {
        let fixture = cut_off_child("codex").await;
        let reloaded = Some("current turn stopped by session reload".to_owned());
        let hub = &fixture.state.hub;
        hub.set_status("child", Status::Interrupted, reloaded);
        assert!(!reconcile_once(&fixture.state).await);
        assert_ne!(told(&fixture).await.0, SubagentState::Running);
    }
}
