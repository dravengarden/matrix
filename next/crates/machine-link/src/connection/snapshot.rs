//! Mirror the broker's worker event updates (68e580ad7a). A prompt's
//! snapshot precedes its acknowledgement and can outlive the whole turn.
use machine_wire::{RuntimeEvent as Event, UncertainEffect, WorkerSnapshot, WorkerState};

pub(super) fn observe(w: &mut WorkerSnapshot, e: &Event) {
    match e {
        Event::Status { state, detail } => {
            w.state = state.clone();
            w.exit_detail.clone_from(detail);
        }
        Event::UndeliveredPrompt { .. } => {
            w.pending_prompt_count = w.pending_prompt_count.saturating_sub(1);
        }
        Event::TurnStarted { turn_id, .. } => {
            w.current_turn_id = Some(turn_id.clone());
            w.state = WorkerState::Busy;
            w.pending_prompt_count = w.pending_prompt_count.saturating_sub(1);
            w.native_cycle_id = None;
            if w.agent_session_id.is_some() {
                w.native_thread_materialized = Some(true);
            }
        }
        Event::TurnEnded { turn_id, .. } if w.current_turn_id.as_ref() == Some(turn_id) => {
            w.current_turn_id = None;
            w.pending_permissions.clear();
            if w.state == WorkerState::Busy {
                w.state = WorkerState::Running;
            }
        }
        Event::PermissionRequest { request_id, .. }
            if !w.pending_permissions.contains(request_id) =>
        {
            w.pending_permissions.push(request_id.clone())
        }
        Event::PermissionResolved { request_id, .. } => {
            w.pending_permissions.retain(|id| id != request_id)
        }
        Event::AgentSessionId {
            agent_session_id,
            materialized,
        } => {
            if *materialized || w.agent_session_id.as_ref() != Some(agent_session_id) {
                w.native_thread_materialized = Some(*materialized);
            }
            w.agent_session_id = Some(agent_session_id.clone());
        }
        Event::Update { update, .. } => match update["sessionUpdate"].as_str() {
            Some("cowboy_background_tasks") => {
                let count = |name: &str| update[name].as_u64().and_then(|n| u32::try_from(n).ok());
                w.background_tasks = count("count");
                if w.reports_worker_pins {
                    w.worker_pinned_background_tasks = count("workerPins");
                }
            }
            Some("cowboy_native_cycle") => {
                w.native_cycle_id = update["cycleId"].as_str().map(str::to_owned);
                w.native_cycle_active = w.native_cycle_id.is_some();
            }
            Some("cowboy_uncertain_effect") => {
                let sequence = update["sequence"].as_u64().unwrap_or_default();
                if w.uncertain_effect
                    .as_ref()
                    .is_none_or(|e| e.sequence < sequence)
                {
                    w.uncertain_effect = Some(UncertainEffect {
                        method: update["method"].as_str().unwrap_or("request").to_owned(),
                        sequence,
                    });
                }
            }
            _ => {}
        },
        _ => {}
    }
}
