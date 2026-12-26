use std::collections::HashSet;

use serde::Serialize;

use crate::core::SessionMeta;
use crate::runtime_wire::{WorkerState, worker_task};
use crate::store::background_commands::{BackgroundCommandRecord, BackgroundCommandState};
use crate::store::subagents::{SubagentSessionRecord, SubagentTurnRecord, SubagentTurnState};
use crate::store::worker_tasks::Observation;

use super::AppState;

pub(super) use worker_task::Status;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(super) struct TaskRow {
    pub task_id: String,
    pub aliases: Vec<String>,
    pub kind: &'static str,
    pub entity_type: &'static str,
    pub source: &'static str,
    pub status: Status,
    pub needs_user_action: bool,
    pub result_delivery: &'static str,
    pub outcome_detail: Option<String>,
    pub reporting_freshness: &'static str,
    pub title: String,
    pub command_preview: Option<String>,
    pub started_at_ms: Option<i64>,
    pub task_kind: Option<&'static str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub background_confirmed: bool,
    pub due_at_ms: Option<i64>,
    pub ended_at_ms: Option<i64>,
    pub updated_at_ms: i64,
    pub stop_capability: &'static str,
    pub output_capability: &'static str,
    pub output_total_bytes: Option<i64>,
    pub child_session_id: Option<String>,
    pub delivery_worker_epoch: Option<String>,
    pub delivery_turn_id: Option<String>,
    pub turn_seq: Option<i64>,
    pub assignment_generation: Option<u64>,
    pub anchor_seq: Option<u64>,
    #[serde(skip)]
    pub terminal_target: Option<worker_task::TerminalTarget>,
}

impl TaskRow {
    fn new(
        task_id: String,
        source: &'static str,
        kind: &'static str,
        entity_type: &'static str,
        status: Status,
        title: String,
        updated_at_ms: i64,
    ) -> Self {
        Self {
            task_id,
            aliases: Vec::new(),
            kind,
            entity_type,
            source,
            status,
            needs_user_action: status == Status::WaitingInput,
            result_delivery: "unknown",
            outcome_detail: None,
            reporting_freshness: "live",
            title,
            command_preview: None,
            started_at_ms: None,
            task_kind: None,
            background_confirmed: false,
            due_at_ms: None,
            ended_at_ms: None,
            updated_at_ms,
            stop_capability: "none",
            output_capability: "none",
            output_total_bytes: None,
            child_session_id: None,
            delivery_worker_epoch: None,
            delivery_turn_id: None,
            turn_seq: None,
            assignment_generation: None,
            anchor_seq: None,
            terminal_target: None,
        }
    }

    fn command(row: BackgroundCommandRecord, live: bool) -> Self {
        let status = match row.state {
            BackgroundCommandState::Starting => Status::Starting,
            BackgroundCommandState::Running => Status::Running,
            BackgroundCommandState::Stopping => Status::Stopping,
            BackgroundCommandState::Completed => Status::Done,
            BackgroundCommandState::Failed => Status::Failed,
            BackgroundCommandState::Expired => Status::Expired,
            BackgroundCommandState::Stopped => Status::Stopped,
            BackgroundCommandState::Interrupted => Status::Interrupted,
        };
        let mut task = Self::new(
            format!("target_bg_command:{}", row.command_id),
            "target_bg_command",
            "command",
            "command",
            status,
            row.command_preview.clone(),
            row.updated_at_ms,
        );
        task.aliases.push(row.command_id);
        task.command_preview = Some(row.command_preview);
        task.started_at_ms = row.started_at_ms;
        task.ended_at_ms = row.finished_at_ms;
        task.outcome_detail = row.reason;
        task.output_capability = "stream_offset";
        task.output_total_bytes = Some(row.output_total_bytes);
        task.assignment_generation = Some(1);
        if status.is_active() && !live {
            task.reporting_freshness = "stale";
        } else if matches!(status, Status::Starting | Status::Running) {
            task.stop_capability = "supported";
        }
        task
    }

    fn subagent(rec: &SubagentSessionRecord, turn: SubagentTurnRecord, cancellable: bool) -> Self {
        let status = match turn.state {
            SubagentTurnState::Starting => Status::Starting,
            SubagentTurnState::Running
                if matches!(
                    turn.cancel_state.as_deref(),
                    Some("requested" | "queued" | "accepted")
                ) =>
            {
                Status::Stopping
            }
            SubagentTurnState::Running => Status::Running,
            SubagentTurnState::Completed => Status::Done,
            SubagentTurnState::Stopped => Status::Stopped,
            SubagentTurnState::Failed => Status::Failed,
        };
        let mut task = Self::new(
            format!("tier_b_durable:{}:{}", rec.subagent_id, turn.turn_seq),
            "tier_b_durable",
            "subagent",
            "subagent",
            status,
            rec.role.clone(),
            turn.finished_at_ms.unwrap_or(rec.updated_at_ms),
        );
        task.aliases.push(rec.subagent_id.clone());
        task.child_session_id = Some(rec.child_session_id.clone());
        task.started_at_ms = Some(turn.created_at_ms);
        task.ended_at_ms = turn.finished_at_ms;
        task.outcome_detail = turn.error.or(turn.cancel_error);
        task.delivery_worker_epoch = turn.delivery_worker_epoch;
        task.delivery_turn_id = turn.delivery_turn_id;
        task.turn_seq = Some(turn.turn_seq);
        task.output_capability = "transcript";
        if status == Status::Running && cancellable && turn.cancel_state.is_none() {
            task.stop_capability = "supported";
        }
        task
    }

    fn call(rec: crate::managed_calls::lifecycle::Record) -> Self {
        use crate::managed_calls::lifecycle::State;
        let status = match rec.state {
            State::Queued => Status::Queued,
            State::Starting => Status::Starting,
            State::Running => Status::Running,
            State::WaitingInput => Status::WaitingInput,
            State::Stopping => Status::Stopping,
            State::Completed => Status::Done,
            State::Failed => Status::Failed,
            State::Cancelled => Status::Stopped,
        };
        let mut task = Self::new(
            format!("managed_call:{}", rec.call_id),
            "managed_call",
            "call",
            "call",
            status,
            rec.labels
                .get("title")
                .cloned()
                .unwrap_or_else(|| format!("{} call", rec.provider)),
            rec.updated_at_ms,
        );
        task.aliases.push(rec.call_id);
        task.started_at_ms = rec.started_at_ms;
        task.ended_at_ms = rec.finished_at_ms;
        if rec.state != State::Queued {
            task.child_session_id = Some(rec.child_session_id);
        }
        task.output_capability = "transcript";
        task.outcome_detail = rec.error.map(|error| error.code);
        task.assignment_generation = Some(1);
        if status.is_active() && rec.cancel_requested_at_ms.is_none() && status != Status::Stopping
        {
            task.stop_capability = "supported";
        }
        task
    }

    fn observed(observed: &Observation, task: worker_task::Task, live: bool) -> Self {
        let source = observed.report.source.as_str();
        let entity = task.entity_type.as_str();
        let key = serde_json::json!([
            source,
            observed.report.owner,
            observed.worker_incarnation,
            entity,
            task.task_id,
            task.assignment_generation,
        ]);
        let state = if observed.worker_exited && task.status.is_active() {
            Status::Interrupted
        } else {
            task.status
        };
        let mut row = Self::new(
            format!(
                "{source}:{}",
                crate::admin::hex_sha256(key.to_string().as_bytes())
            ),
            source,
            match (source, entity) {
                (_, "subagent") => "subagent",
                ("remote_claude_keeper", _) => "command",
                _ => "tool",
            },
            entity,
            state,
            task.title,
            observed.report.observed_at_ms,
        );
        row.aliases.push(task.task_id);
        row.assignment_generation = task.assignment_generation;
        row.outcome_detail = task.outcome;
        row.task_kind = task.task_kind.map(worker_task::TaskKind::as_str);
        row.background_confirmed = task.background_confirmed;
        row.ended_at_ms = task.ended_at_ms;
        row.started_at_ms = task.started_at_ms;
        row.due_at_ms = task.due_at_ms;
        row.command_preview = task.detail;
        if !live && state.is_active() {
            row.reporting_freshness = "stale";
        }
        if observed.report.source == worker_task::Source::DirectNativeObserved {
            if !state.is_active() && row.outcome_detail.is_none() {
                row.outcome_detail = Some("ended (exit status unknown)".to_owned());
                row.reporting_freshness = "unreported";
            }
            return row;
        }
        row.output_capability = "transcript";
        if live
            && state.is_active()
            && matches!(
                observed.report.source,
                worker_task::Source::NativeAcp | worker_task::Source::RemoteClaudeKeeper
            )
            && task.entity_type == worker_task::EntityType::Terminal
            && task.can_cancel_terminal
            && let Some(generation) = task.assignment_generation
        {
            row.delivery_worker_epoch = Some(observed.worker_incarnation.clone());
            row.terminal_target = Some(worker_task::TerminalTarget {
                worker_epoch: observed.worker_incarnation.clone(),
                owner: observed.report.owner.clone(),
                terminal_id: row.aliases[0].clone(),
                assignment_generation: generation,
            });
        }
        row
    }
}

fn owner_unavailable(state: &AppState, meta: &SessionMeta) -> bool {
    meta.closing
        || matches!(
            state.hub.status(&meta.id),
            Some(
                crate::core::Status::Exited
                    | crate::core::Status::Crashed
                    | crate::core::Status::Interrupted
            )
        )
}

/// Native results belong to the provider, not to the Matrix notice queue.
fn project_native_owner(row: &mut TaskRow, unavailable: bool, worker_ended: bool) {
    row.result_delivery = if unavailable { "unknown" } else { "delivered" };
    if unavailable && row.status.is_active() {
        // A sleeping owner cannot service a native input request. Keep stale
        // observations neutral without releasing an unproven worker pin.
        row.needs_user_action = false;
        row.stop_capability = "none";
        row.terminal_target = None;
        row.reporting_freshness = "stale";
    }
    if worker_ended && row.status.is_active() {
        row.status = Status::Interrupted;
        row.needs_user_action = false;
        row.stop_capability = "none";
        row.terminal_target = None;
        row.reporting_freshness = "unreported";
        if row.outcome_detail.is_none() {
            row.outcome_detail = Some("ended (exit status unknown)".into());
        }
    }
}

fn result_delivery(
    state: Option<crate::store::NoticeDeliveryState>,
    reason: Option<&str>,
) -> &'static str {
    use crate::store::NoticeDeliveryState::*;
    match state {
        Some(Accepted | Consumed) => "delivered",
        // Wake/recovery retries Enqueued notices, not Unknown notices marked
        // parent_unavailable or turn_not_completed. See managed_calls/
        // notice_delivery.rs (wake_notices_for_machine, reconcile_absent_notice)
        // and background_commands/reconcile.rs. Owner exit alone is not evidence.
        Some(Unknown) if matches!(reason, Some("parent_unavailable" | "turn_not_completed")) => {
            "undeliverable"
        }
        _ => "unknown",
    }
}

#[derive(Default)]
pub(super) struct Projection {
    pub tasks: Vec<TaskRow>,
    // Evidence scoped to the observations read by this projection. The
    // periodic observer may persist it; HTTP reads remain passive.
    pub retirements: HashSet<String>,
}

pub(super) async fn load(state: &AppState, meta: &SessionMeta) -> anyhow::Result<Projection> {
    let Some(store) = state.store.as_ref() else {
        return Ok(Projection::default());
    };
    let (commands, subagents, calls, observations) = tokio::try_join!(
        store.list_background_commands(&meta.id, None, 200),
        store.list_subagent_sessions(&meta.id),
        store.managed_calls(&meta.id, None),
        store.worker_task_observations(&meta.id),
    )?;
    let owner = meta.owner_user_id.as_deref().unwrap_or("system");
    let mut tasks = Vec::new();
    for command in commands
        .into_iter()
        .filter(|command| command.owner_user_id == owner)
    {
        let live = state.machine_control.machine_supports(
            &command.target_machine_id,
            crate::machine_protocol::BACKGROUND_COMMANDS_PROTOCOL_VERSION,
        );
        let delivery = if command.state == BackgroundCommandState::Failed {
            let completion_id = crate::store::background_commands::completion_id_for_bg_command(
                &command.command_id,
            );
            store
                .background_command_notice(&meta.id, &completion_id)
                .await?
        } else {
            None
        };
        let mut row = TaskRow::command(command, live);
        row.result_delivery = result_delivery(
            delivery.as_ref().map(|notice| notice.state),
            delivery
                .as_ref()
                .and_then(|notice| notice.reason.as_deref()),
        );
        tasks.push(row);
    }
    for rec in subagents
        .into_iter()
        .filter(|rec| rec.owner_user_id == owner)
    {
        let live = state.supervisor.delivery_target(&rec.child_session_id);
        for turn in store
            .list_subagent_turns(&rec.subagent_id)
            .await?
            .into_iter()
            .rev()
            .take(20)
        {
            let cancellable = live
                .as_ref()
                .zip(turn.stop_target())
                .is_some_and(|(live, turn)| {
                    live.worker_epoch == turn.delivery_worker_epoch
                        && live.turn_id == turn.delivery_turn_id
                });
            let mut row = TaskRow::subagent(&rec, turn, cancellable);
            let unavailable = owner_unavailable(state, meta);
            project_native_owner(&mut row, unavailable, unavailable);
            tasks.push(row);
        }
    }
    let ids: Vec<_> = calls.iter().map(|call| call.call_id.clone()).collect();
    let deliveries = store
        .call_notice_deliveries_for_parent(&meta.id, &ids)
        .await?;
    for call in calls {
        let delivery = deliveries.get(&call.call_id);
        let mut row = TaskRow::call(call);
        row.result_delivery = result_delivery(
            delivery.map(|notice| notice.state),
            delivery.and_then(|notice| notice.reason.as_deref()),
        );
        tasks.push(row);
    }
    let runtime = state
        .runtime_router
        .runtime(&meta.machine_id)
        .filter(|runtime| runtime.connected());
    let snapshot = runtime
        .as_ref()
        .and_then(|runtime| runtime.worker_snapshot(&meta.id));
    let runtime = runtime.filter(|runtime| runtime.connected());
    let worker = snapshot.as_ref().filter(|worker| {
        runtime.is_some()
            && worker.has_connected_owner()
            && matches!(
                worker.state,
                WorkerState::Running | WorkerState::Busy | WorkerState::Draining
            )
    });
    // Re-read status after the asynchronous Store reads. Don't treat a
    // starting or crashed-draining snapshot as proof of an absent worker,
    // even if its lifecycle update is still catching up in the Hub.
    let absent = runtime.is_some()
        && worker.is_none()
        && snapshot
            .as_ref()
            .is_none_or(|worker| worker.state == WorkerState::Exited)
        && matches!(
            state.hub.status(&meta.id),
            Some(crate::core::Status::Exited | crate::core::Status::Interrupted)
        );
    let mut retirements = HashSet::new();
    for mut observation in observations {
        let superseded =
            worker.is_some_and(|worker| worker.worker_epoch != observation.worker_incarnation);
        if !observation.worker_exited && (superseded || absent) {
            retirements.insert(observation.worker_incarnation.clone());
            observation.worker_exited = true;
        }
        let live = !observation.worker_exited
            && observation.report.fresh
            && worker.is_some_and(|worker| worker.worker_epoch == observation.worker_incarnation);
        for task in &observation.report.tasks {
            let mut row = TaskRow::observed(&observation, task.clone(), live);
            // Preserve the worker-retirement proof and active-worker accounting.
            // A disconnected/starting incarnation remains stale until proven gone.
            let unavailable = owner_unavailable(state, meta);
            project_native_owner(&mut row, unavailable, observation.worker_exited);
            if row.terminal_target.as_ref().is_some_and(|target| {
                runtime.as_ref().is_some_and(|runtime| {
                    runtime.can_cancel_acp_terminal(&meta.id, &target.worker_epoch)
                })
            }) {
                row.stop_capability = "supported";
            } else {
                row.terminal_target = None;
            }
            tasks.push(row);
        }
    }
    tasks.sort_by_key(|task| {
        (
            !task.status.is_active(),
            std::cmp::Reverse(task.updated_at_ms),
        )
    });
    Ok(Projection { tasks, retirements })
}

#[cfg(test)]
mod tests {
    use super::*;
    use worker_task::{EntityType, Report, Source, Task};

    #[test]
    fn delivery_projection_requires_affirmative_evidence() {
        use crate::store::NoticeDeliveryState::*;
        for reason in [None, Some("parent_unavailable"), Some("turn_not_completed")] {
            assert_eq!(result_delivery(Some(Consumed), reason), "delivered");
            assert_eq!(result_delivery(Some(Accepted), reason), "delivered");
            assert_eq!(result_delivery(Some(Enqueued), reason), "unknown");
            assert_eq!(result_delivery(Some(PendingSync), reason), "unknown");
            assert_eq!(result_delivery(None, reason), "unknown");
        }
        assert_eq!(result_delivery(Some(Unknown), None), "unknown");
        assert_eq!(
            result_delivery(Some(Unknown), Some("dispatch_unconfirmed")),
            "unknown"
        );
        for reason in ["parent_unavailable", "turn_not_completed"] {
            assert_eq!(
                result_delivery(Some(Unknown), Some(reason)),
                "undeliverable"
            );
        }
    }

    #[test]
    fn hibernated_owner_only_pins_explicitly_lost_matrix_notice() {
        let mut rows = Vec::new();
        for kind in [
            Some("timer"),
            Some("timer"),
            Some("timer"),
            Some("cron"),
            Some("workflow"),
            None,
        ] {
            let mut row = TaskRow::new(
                "id".into(),
                "direct_native_observed",
                "tool",
                "tool",
                Status::WaitingInput,
                "Native".into(),
                100,
            );
            row.task_kind = kind;
            project_native_owner(&mut row, false, false);
            assert_eq!(row.result_delivery, "delivered");
            project_native_owner(&mut row, true, false);
            assert_eq!(row.status, Status::WaitingInput);
            assert_eq!(row.reporting_freshness, "stale");
            assert!(!row.needs_user_action);
            project_native_owner(&mut row, true, true);
            assert_eq!(row.status, Status::Interrupted);
            assert!(!row.needs_user_action);
            assert_eq!(row.result_delivery, "unknown");
            rows.push(row);
        }
        let mut subagent = TaskRow::new(
            "agent".into(),
            "tier_b_durable",
            "subagent",
            "subagent",
            Status::Running,
            "Native agent".into(),
            100,
        );
        project_native_owner(&mut subagent, true, true);
        assert_eq!(subagent.status, Status::Interrupted);
        rows.push(subagent);
        let mut call = TaskRow::new(
            "call".into(),
            "managed_call",
            "call",
            "call",
            Status::Failed,
            "Call".into(),
            100,
        );
        call.result_delivery = result_delivery(
            Some(crate::store::NoticeDeliveryState::Unknown),
            Some("parent_unavailable"),
        );
        rows.push(call);
        assert_eq!(
            rows.iter()
                .filter(|row| row.result_delivery == "undeliverable")
                .map(|row| row.kind)
                .collect::<Vec<_>>(),
            ["call"]
        );
    }

    #[test]
    fn observed_session_tasks_project_structured_metadata() {
        use serde_json::json;

        let observation = Observation {
            worker_incarnation: "worker".into(),
            source_rev: 1,
            worker_exited: false,
            report: Report {
                source: Source::DirectNativeObserved,
                owner: "native".into(),
                tasks: vec![],
                observed_at_ms: 150,
                fresh: true,
            },
        };
        for (kind, due, detail) in [
            (Some("timer"), Some(200), Some("Reminder")),
            (Some("cron"), None, Some("0 12 * * *")),
            (Some("command"), None, Some("pwd")),
            (Some("daemon"), None, Some("python -m http.server")),
            (None, None, None),
        ] {
            let mut payload = json!({
                "entity_type": "tool", "task_id": "id", "status": "running",
                "title": "Observed", "assignment_generation": null, "outcome": null
            });
            let start = kind.map(|_| 100);
            if kind.is_some() {
                payload["task_kind"] = json!(kind);
                payload["started_at_ms"] = json!(start);
                payload["due_at_ms"] = json!(due);
                payload["detail"] = json!(detail);
            }
            let task: Task = serde_json::from_value(payload).unwrap();
            let row = serde_json::to_value(TaskRow::observed(&observation, task, true)).unwrap();
            assert_eq!(row["task_kind"], json!(kind));
            assert_eq!(row["started_at_ms"], json!(start));
            assert_eq!(row["due_at_ms"], json!(due));
            assert_eq!(row["command_preview"], json!(detail));
            assert_eq!(row["status"], "running");
        }
    }

    #[test]
    fn direct_native_session_tasks_only_report_known_outcomes() {
        let task = Task {
            entity_type: EntityType::Terminal,
            task_id: "command".into(),
            assignment_generation: Some(1),
            can_cancel_terminal: true,
            status: Status::Running,
            title: "Native command".into(),
            outcome: None,
            task_kind: None,
            background_confirmed: false,
            ended_at_ms: None,
            started_at_ms: None,
            due_at_ms: None,
            detail: None,
        };
        let mut observation = Observation {
            worker_incarnation: "worker".into(),
            source_rev: 1,
            worker_exited: false,
            report: Report {
                source: Source::DirectNativeObserved,
                owner: "native-session".into(),
                tasks: vec![task.clone()],
                observed_at_ms: 100,
                fresh: true,
            },
        };

        let live = TaskRow::observed(&observation, task.clone(), true);
        assert_eq!(live.stop_capability, "none");
        assert_eq!(live.output_capability, "none");
        assert!(live.terminal_target.is_none());
        assert_eq!(live.reporting_freshness, "live");

        let disconnected = TaskRow::observed(&observation, task.clone(), false);
        assert_eq!(disconnected.status, Status::Running);
        assert_eq!(disconnected.reporting_freshness, "stale");
        assert_eq!(disconnected.outcome_detail, None);

        observation.worker_exited = true;
        let ended = TaskRow::observed(&observation, task.clone(), false);
        assert_eq!(ended.status, Status::Interrupted);
        assert_eq!(
            ended.outcome_detail.as_deref(),
            Some("ended (exit status unknown)")
        );
        assert_eq!(ended.reporting_freshness, "unreported");

        let known = TaskRow::observed(
            &observation,
            Task {
                status: Status::Failed,
                outcome: Some("exit status 2".into()),
                background_confirmed: true,
                ended_at_ms: Some(95),
                ..task
            },
            false,
        );
        assert_eq!(known.status, Status::Failed);
        assert_eq!(known.outcome_detail.as_deref(), Some("exit status 2"));
        assert_eq!(known.reporting_freshness, "live");
        assert!(known.background_confirmed);
        assert_eq!(known.ended_at_ms, Some(95));
    }

    #[test]
    fn disconnected_observations_remain_stale_with_unique_assignment_keys() {
        let task = Task {
            entity_type: EntityType::Terminal,
            task_id: "42".into(),
            assignment_generation: Some(2),
            can_cancel_terminal: false,
            status: Status::Running,
            title: "Background task".into(),
            outcome: None,
            task_kind: None,
            background_confirmed: false,
            ended_at_ms: None,
            started_at_ms: None,
            due_at_ms: None,
            detail: None,
        };
        let observation = Observation {
            worker_incarnation: "worker".into(),
            source_rev: 3,
            worker_exited: false,
            report: Report {
                source: Source::NativeAcp,
                owner: "child-session".into(),
                tasks: vec![task.clone()],
                observed_at_ms: 100,
                fresh: true,
            },
        };
        let stale = TaskRow::observed(&observation, task.clone(), false);
        assert_eq!(stale.reporting_freshness, "stale");
        assert_eq!(stale.status, Status::Running);
        assert_eq!(stale.stop_capability, "none");
        let tool = TaskRow::observed(
            &observation,
            Task {
                entity_type: EntityType::Tool,
                ..task.clone()
            },
            true,
        );
        let reopened = TaskRow::observed(
            &observation,
            Task {
                assignment_generation: Some(3),
                ..task
            },
            true,
        );
        assert_ne!(stale.task_id, tool.task_id);
        assert_ne!(stale.task_id, reopened.task_id);
    }

    #[test]
    fn calls_vector_tasks() {
        use crate::store::NoticeDeliveryState;
        use serde_json::json;
        let emit = |id: &str, fact: serde_json::Value, row: TaskRow| {
            let answer = json!({"tag":"tasks","rows":[{"id":row.task_id,"kind":row.kind,
                "title":row.title,"status":row.status,"needs_user_action":row.needs_user_action,
                "result_delivery":row.result_delivery,"reporting_freshness":row.reporting_freshness,
                "outcome_detail":row.outcome_detail}]});
            println!(
                "CALLS_VECTOR {}",
                json!([id,{"tag":"tasks","items":[fact]},answer])
            );
        };
        for (id, status, exited, unavailable) in [
            ("disconnected", Status::Running, false, false),
            ("unavailable", Status::WaitingInput, false, true),
            ("exited", Status::Running, true, false),
        ] {
            let task = Task {
                entity_type: EntityType::Terminal,
                task_id: "example".into(),
                assignment_generation: Some(1),
                can_cancel_terminal: false,
                status,
                title: "Example".into(),
                outcome: None,
                task_kind: None,
                background_confirmed: false,
                ended_at_ms: None,
                started_at_ms: None,
                due_at_ms: None,
                detail: None,
            };
            let observed = Observation {
                worker_incarnation: "example-worker".into(),
                source_rev: 1,
                worker_exited: exited,
                report: Report {
                    source: Source::DirectNativeObserved,
                    owner: "sample".into(),
                    tasks: vec![task.clone()],
                    observed_at_ms: 100,
                    fresh: true,
                },
            };
            let mut row = TaskRow::observed(&observed, task, false);
            project_native_owner(&mut row, unavailable, exited);
            let fact = json!({"id":row.task_id,"source":observed.report.source.as_str(),
                "entity":"terminal","title":"Example","state":status,"updated":100,
                "live":false,"unavailable":unavailable,"exited":exited});
            emit(id, fact, row);
        }
        for (state, delivery, reason) in [
            ("completed", NoticeDeliveryState::Accepted, None),
            (
                "cancelled",
                NoticeDeliveryState::Unknown,
                Some("parent_unavailable"),
            ),
        ] {
            let rec = serde_json::from_value(json!({
                "schema":1,"call_id":"sample","request_id":"op","request_digest":"digest",
                "provider":"sample","purpose":"review","access":"read-only","labels":{},
                "placement":{"service_id":"s","parent_session_id":"p","parent_revision":"r",
                    "machine_id":"m","workspace_id":"w","cwd":"/workspace"},
                "child_session_id":"child","state":state,"revision":2,
                "created_at_ms":1,"updated_at_ms":2,"finished_at_ms":2
            }))
            .unwrap();
            let mut row = TaskRow::call(rec);
            row.result_delivery = result_delivery(Some(delivery), reason);
            let mut fact = json!({"id":"managed_call:sample","source":"managed_call","entity":"call",
                "provider":"sample","state":state,"updated":2,"live":true,"unavailable":false,
                "exited":false,"delivery":delivery});
            if let Some(reason) = reason {
                fact["reason"] = json!(reason);
            }
            emit(state, fact, row);
        }
    }
}
