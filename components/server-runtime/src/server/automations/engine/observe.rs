//! Turn observation, persisted history reconciliation, structured outcome
//! resolution, checkpoint finalization, and auto-hibernation for Cowboy
//! Automations (`docs/automations.md` §5.3–§5.4).

use std::sync::Arc;
use std::time::Duration;

use super::super::super::AppState;
use super::super::ledger::Ledger;
use super::super::{ServicePolicy, now_ms};
use super::launch::{CheckpointError, commit_machine_checkpoint, discard_and_fail};
use super::{NOTIFY_EXPIRY_MS, next_slot_after_completion};
use crate::automations::spec::{AutomationSpecV1, UnparsedOutcomeDefault};
use crate::automations::{AutomationOutcomeV1, ReportedOutcomeKind, parse_duration_ms};
use crate::core::{Envelope, Event, Outbound, Status};
use crate::store::automations::{
    AutomationRevisionRecord, AutomationRunRecord, RunState, SettleRunInput, StateDisposition,
    TriggerSource,
};

const AUTO_HIBERNATE_GRACE_SECS: u64 = 30;

enum TurnObservation {
    Ended(Result<(), (&'static str, String)>),
    TimedOut,
    Stopped,
}

/// Observe a live bound automation run until `TurnEnd`, worker crash/exit,
/// external stop/pause/archive, or timeout, reconciling against persisted
/// session history on lag or attach.
pub(super) async fn observe_bound_run(
    state: Arc<AppState>,
    run: AutomationRunRecord,
    presubscribed: Option<tokio::sync::broadcast::Receiver<Arc<crate::core::FanoutFrame>>>,
) {
    let Some(store) = state.automations.ledger().cloned() else {
        return;
    };
    let Some(session_id) = run.session_id.clone() else {
        return;
    };
    let policy = ServicePolicy::from_state(&state);
    let Ok(Some(revision)) = store.get_automation_revision(&run.revision_id).await else {
        return;
    };
    let Ok(spec) = serde_json::from_str::<AutomationSpecV1>(&revision.canonical_config_json) else {
        return;
    };
    let timeout_ms = parse_duration_ms(&spec.agent.timeout)
        .unwrap_or(policy.default_timeout_ms)
        .clamp(60_000, policy.max_timeout_ms);
    // Honor elapsed wall time so re-attached observers after restart never extend timeout.
    let started_at_ms = run.started_at_ms.unwrap_or(run.created_at_ms);
    let remaining_ms = started_at_ms
        .saturating_add(timeout_ms)
        .saturating_sub(now_ms())
        .max(0);
    let deadline = tokio::time::Instant::now()
        + Duration::from_millis(u64::try_from(remaining_ms).unwrap_or(0));
    let mut events = presubscribed.unwrap_or_else(|| state.hub.subscribe());
    let mut shutdown = state.shutdown.clone();
    let mut started = false;

    let observation = match persisted_turn_end(&state, &session_id, run.command_id.as_deref()).await
    {
        Ok(Some(stop_reason)) => validate_stop_reason(&stop_reason).map(TurnObservation::Ended),
        Ok(None) => {
            wait_for_turn_completion(
                &state,
                &store,
                &run.id,
                &session_id,
                run.command_id.as_deref(),
                deadline,
                &mut events,
                &mut shutdown,
                &mut started,
            )
            .await
        }
        Err(error) => {
            tracing::warn!(%error, "automation history unavailable; defer recovery");
            return;
        }
    };
    let Some(observation) = observation else {
        return; // Controller shutting down; crash recovery will reconcile cleanly.
    };

    match observation {
        TurnObservation::TimedOut => {
            let now = now_ms();
            let _ = store
                .request_stop_automation_run(&run.id, "run_timeout", now)
                .await;
            let _ = state.supervisor.cancel_automation_turn(&session_id);
            let _ = state.supervisor.stop_automation_worker(&session_id);
            state.automations.notify_stop();
        }
        TurnObservation::Stopped => {
            let _ = state.supervisor.cancel_automation_turn(&session_id);
            let _ = state.supervisor.stop_automation_worker(&session_id);
            state.automations.wake();
        }
        TurnObservation::Ended(turn_result) => {
            finalize_observed_turn(
                &state,
                &store,
                &revision,
                &spec,
                &run,
                &session_id,
                policy,
                turn_result,
            )
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn wait_for_turn_completion(
    state: &AppState,
    store: &Ledger,
    run_id: &str,
    session_id: &str,
    command_id: Option<&str>,
    deadline: tokio::time::Instant,
    events: &mut tokio::sync::broadcast::Receiver<Arc<crate::core::FanoutFrame>>,
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
    started: &mut bool,
) -> Option<TurnObservation> {
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                return Some(TurnObservation::TimedOut);
            }
            _ = state.automations.stop_wake.notified() => {
                if let Ok(Some(cur)) = store.get_automation_run(run_id).await
                    && (cur.state == RunState::Stopping || cur.state.is_terminal())
                {
                    return Some(TurnObservation::Stopped);
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return None;
                }
            }
            recv = events.recv() => {
                match recv {
                    Ok(frame) => match frame.outbound() {
                        Outbound::Event { envelope } if envelope.session_id == session_id => {
                            if let Event::TurnEnd { stop_reason, .. } = &envelope.event {
                                return validate_stop_reason(stop_reason).map(TurnObservation::Ended);
                            }
                        }
                        Outbound::SessionUpdated { session } if session.id == session_id => {
                            if matches!(session.status, Status::Running | Status::Busy) {
                                *started = true;
                            } else if matches!(session.status, Status::Crashed)
                                || (*started && matches!(session.status, Status::Exited))
                            {
                                match persisted_turn_end(state, session_id, command_id).await {
                                    Ok(Some(stop_reason)) => return validate_stop_reason(&stop_reason).map(TurnObservation::Ended),
                                    Ok(None) => {},
                                    Err(error) => {
                                        tracing::warn!(%error, "automation history unavailable; defer recovery");
                                        return None;
                                    }
                                }
                                return Some(TurnObservation::Ended(Err((
                                    "worker_terminated",
                                    "Session terminated before TurnEnd".to_owned(),
                                ))));
                            }
                        }
                        _ => {}
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if let Ok(Some(stop_reason)) =
                            persisted_turn_end(state, session_id, command_id).await
                        {
                            return validate_stop_reason(&stop_reason).map(TurnObservation::Ended);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        return Some(TurnObservation::Ended(Err((
                            "hub_closed",
                            "Hub broadcast closed".to_owned(),
                        ))));
                    }
                }
            }
        }
    }
}

fn validate_stop_reason(stop_reason: &str) -> Option<Result<(), (&'static str, String)>> {
    if matches!(stop_reason, "end_turn" | "EndTurn") {
        Some(Ok(()))
    } else {
        Some(Err((
            "turn_aborted",
            format!("Automation turn ended with non-completion stop_reason `{stop_reason}`"),
        )))
    }
}

pub(super) async fn persisted_turn_end(
    state: &AppState,
    session_id: &str,
    command_id: Option<&str>,
) -> anyhow::Result<Option<String>> {
    let history = state
        .hub
        .history_page(session_id, u64::MAX)
        .map(|(rows, _, _)| rows)
        .unwrap_or_default();
    if let Some(reason) = extract_turn_end_stop_reason(&history, command_id) {
        return Ok(Some(reason));
    }
    let Some(store) = state.store.as_ref() else {
        return Ok(None);
    };
    let evidence = store
        .automation_turn_evidence(session_id, command_id)
        .await?;
    if evidence.interrupted || evidence.stop_reason.is_some() {
        return Ok(evidence.stop_reason);
    }
    // The durable echo can predate the bounded hot page while the turn end
    // is still in the writer's live suffix. Combine that exact sequence
    // boundary with the in-memory events, rather than declaring absence.
    Ok(evidence.echo_seq.and_then(|seq| {
        command_id.and_then(|cmid| {
            turn_end_after(
                &history[history.partition_point(|row| row.seq <= seq)..],
                cmid,
            )
        })
    }))
}

fn extract_turn_end_stop_reason(history: &[Envelope], command_id: Option<&str>) -> Option<String> {
    if let Some(cmid) = command_id {
        let idx = history
            .iter()
            .rposition(|env| env.cmid.as_deref() == Some(cmid))?;
        return turn_end_after(&history[idx + 1..], cmid);
    }
    history.iter().rev().find_map(|env| match &env.event {
        Event::TurnEnd { stop_reason, .. } => Some(stop_reason.clone()),
        _ => None,
    })
}

fn turn_end_after(history: &[Envelope], cmid: &str) -> Option<String> {
    for env in history {
        match &env.event {
            Event::TurnEnd { stop_reason, .. } => return Some(stop_reason.clone()),
            Event::Update { update }
                if update["sessionUpdate"] == "user_message_chunk"
                    && env.cmid.as_deref().is_some_and(|other| other != cmid)
                    && update
                        .pointer("/_meta/cowboyDelivery")
                        .and_then(serde_json::Value::as_str)
                        != Some("current_turn") =>
            {
                return None;
            }
            _ => {}
        }
    }
    None
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(super) async fn finalize_observed_turn(
    state: &Arc<AppState>,
    store: &Ledger,
    revision: &AutomationRevisionRecord,
    spec: &AutomationSpecV1,
    run: &AutomationRunRecord,
    session_id: &str,
    policy: ServicePolicy,
    turn_result: Result<(), (&'static str, String)>,
) {
    let now = now_ms();
    let latest = store
        .get_automation_run(&run.id)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| run.clone());
    if latest.state.is_terminal() {
        let _ = state.supervisor.stop_automation_worker(session_id);
        return;
    }
    if latest.state == RunState::Stopping {
        let _ = state.supervisor.cancel_automation_turn(session_id);
        let _ = state.supervisor.stop_automation_worker(session_id);
        state.automations.wake();
        return;
    }

    match turn_result {
        Ok(()) => {
            if latest.malformed_outcome_attempted {
                discard_and_fail(
                    state,
                    store,
                    revision,
                    spec,
                    &latest,
                    latest.base_state_version,
                    policy,
                    "malformed_outcome_payload",
                    "Agent submitted malformed structured outcome payload",
                )
                .await;
                return;
            }
            commit_and_settle_turn(
                state, store, revision, spec, &latest, session_id, policy, now,
            )
            .await;
        }
        Err((code, detail)) => {
            discard_and_fail(
                state,
                store,
                revision,
                spec,
                &latest,
                latest.base_state_version,
                policy,
                code,
                &detail,
            )
            .await;
            state.automations.clear_backoff(&run.id);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn commit_and_settle_turn(
    state: &Arc<AppState>,
    store: &Ledger,
    revision: &AutomationRevisionRecord,
    spec: &AutomationSpecV1,
    latest: &AutomationRunRecord,
    session_id: &str,
    policy: ServicePolicy,
    now: i64,
) {
    let (terminal, unstructured, headline) = resolve_turn_outcome(latest, spec);
    let commit_state = matches!(
        terminal,
        RunState::Completed | RunState::Quiet | RunState::NeedsAttention
    );
    let checkpoint = commit_machine_checkpoint(
        state,
        &revision.execution_machine_id,
        &latest.automation_id,
        &latest.id,
        latest.base_state_version,
        commit_state,
    )
    .await;
    let (committed_ver, state_digest, disposition) = match checkpoint {
        Ok((disp, ver, dig)) => (
            (disp == StateDisposition::Committed).then_some(ver),
            (disp == StateDisposition::Committed).then_some(dig),
            disp,
        ),
        Err(CheckpointError::Transport(_)) => {
            // Uncertain whether Machine committed; stay in `Settling` and let
            // the reconciler resolve authoritative checkpoint state on reconnect.
            let _ = store
                .mark_automation_run_settling(
                    &latest.id,
                    &[
                        RunState::Running,
                        RunState::SessionStarting,
                        RunState::PreflightRunning,
                    ],
                    now,
                )
                .await;
            state
                .automations
                .record_backoff(&latest.id, &revision.execution_machine_id, now);
            schedule_auto_hibernate(Arc::clone(state), session_id.to_owned());
            state.automations.wake();
            return;
        }
        Err(CheckpointError::Refused(code)) => {
            state.automations.clear_backoff(&latest.id);
            let _ = super::settle_failed(
                state,
                store,
                latest,
                Some(spec),
                policy.max_consecutive_failures,
                "checkpoint_refused",
                &format!("Machine refused checkpoint commit: {code}"),
                StateDisposition::Unchanged,
                None,
                now,
            )
            .await;
            let _ = state.supervisor.stop_automation_worker(session_id);
            return;
        }
    };
    let notify_cat = notify_category_for(spec, terminal);
    let is_scheduled = latest.trigger_source != TriggerSource::Manual;
    let next_after = if is_scheduled {
        next_slot_after_completion(&latest.automation_id, spec, now)
    } else {
        None
    };
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: latest.id.clone(),
            terminal_state: terminal,
            max_consecutive_failures: policy.max_consecutive_failures,
            headline: Some(headline),
            summary_md: latest.summary_md.clone(),
            outcome_json: latest.outcome_json.clone(),
            artifacts_json: latest.artifacts_json.clone(),
            unstructured,
            usage_json: latest.usage_json.clone(),
            error_code: (terminal == RunState::Failed)
                .then(|| "malformed_outcome_payload".to_owned()),
            error_detail: None,
            committed_state_version: committed_ver,
            state_digest,
            state_disposition: Some(disposition),
            notify_category: notify_cat.map(str::to_owned),
            notify_expires_at_ms: notify_cat.map(|_| now.saturating_add(NOTIFY_EXPIRY_MS)),
            next_slot_after_completion: next_after,
            update_schedule_anchor: is_scheduled,
            now_ms: now,
        })
        .await;
    state.automations.clear_backoff(&latest.id);
    schedule_auto_hibernate(Arc::clone(state), session_id.to_owned());
    state.automations.wake();
}

pub(super) fn resolve_turn_outcome(
    run: &AutomationRunRecord,
    spec: &AutomationSpecV1,
) -> (RunState, bool, String) {
    if let Some(raw) = run.outcome_json.as_deref() {
        match AutomationOutcomeV1::parse_bounded(raw.as_bytes()) {
            Ok(parsed) => {
                let state = match parsed.outcome {
                    ReportedOutcomeKind::Quiet => RunState::Quiet,
                    ReportedOutcomeKind::Completed => RunState::Completed,
                    ReportedOutcomeKind::NeedsAttention => RunState::NeedsAttention,
                };
                return (state, false, parsed.headline);
            }
            Err(_) => {
                return (
                    RunState::Failed,
                    false,
                    "Malformed structured outcome payload".to_owned(),
                );
            }
        }
    }
    let state = match spec.outcome.default_on_unparsed {
        UnparsedOutcomeDefault::Completed => RunState::Completed,
        UnparsedOutcomeDefault::NeedsAttention => RunState::NeedsAttention,
    };
    (state, true, format!("{} finished", spec.title))
}

pub(super) fn notify_category_for(
    spec: &AutomationSpecV1,
    terminal: RunState,
) -> Option<&'static str> {
    let key = match terminal {
        RunState::Completed => "completed",
        RunState::NeedsAttention => "needs_attention",
        RunState::Failed => "failed",
        _ => return None,
    };
    spec.outcome
        .notify_on
        .iter()
        .any(|k| k == key)
        .then_some(key)
}

fn schedule_auto_hibernate(state: Arc<AppState>, session_id: String) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(AUTO_HIBERNATE_GRACE_SECS)).await;
        if let Some(info) = state.hub.session_info(&session_id)
            && info.meta.status == Status::Running
        {
            let _ = state.supervisor.hibernate_session(&session_id);
        }
    });
}

#[cfg(test)]
mod residency_tests {
    use super::*;

    #[tokio::test]
    async fn cold_automation_recovers_durable_turn_end_without_hot_log() {
        let fixture = crate::server::peer_notices::tests::document_fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let id = "automation-cold";
        let seed = crate::core::Hub::new();
        seed.create_local_session(
            id.into(),
            "codex".into(),
            "/tmp".into(),
            "fixture".into(),
            crate::core::SessionOrigin::Api,
            false,
        );
        let mut meta = seed.session_info(id).unwrap().meta;
        meta.machine_id = "hawk".into();
        meta.status = Status::Exited;
        store.insert_session(&meta).await.unwrap();
        state.hub.restore_reconciling_runtime_with_cold_tails(
            vec![crate::core::RestoredSession {
                meta,
                log: vec![],
                event_count: 2,
                reached_start: true,
                next_seq: 2,
                queue: vec![],
                drafts: vec![],
                config_options: None,
                config_preferences: serde_json::json!({}),
                mobile_review_state: serde_json::json!({}),
                folder_id: None,
                last_event_at_ms: None,
            }],
            &std::collections::HashMap::from([(
                id.into(),
                crate::core::ColdRestoreProjection::default(),
            )]),
        );
        let mut events = vec![
            Envelope {
                session_id: id.into(),
                seq: 0,
                cmid: Some("cmd".into()),
                event: Event::Update {
                    update: serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"test"}}),
                },
            },
            Envelope {
                session_id: id.into(),
                seq: 1,
                cmid: None,
                event: Event::TurnEnd {
                    stop_reason: "end_turn".into(),
                    usage: None,
                },
            },
        ];
        events.extend((2..5000).map(|seq| Envelope {
            session_id: id.into(),
            seq,
            cmid: None,
            event: Event::Lifecycle {
                status: Status::Exited,
                detail: None,
            },
        }));
        store
            .upsert_event_batch(
                &events,
                &std::collections::HashMap::from([(id.into(), 5000)]),
            )
            .await
            .unwrap();
        assert_eq!(
            persisted_turn_end(state, id, Some("cmd"))
                .await
                .unwrap()
                .as_deref(),
            Some("end_turn")
        );
        assert!(state.hub.snapshot(id).is_none());
    }
}
