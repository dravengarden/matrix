//! Passive task views and explicitly targeted Stop operations.

mod projection;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;

use crate::core::SessionMeta;
use crate::product_auth::ProductPrincipal;
use crate::store::subagents::SubagentStopTarget;

use self::projection::TaskRow;
use super::{AppState, AuthenticatedProductRequest, background_commands, session_is_visible};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/sessions/{id}/tasks", get(list))
        .route("/api/sessions/{id}/tasks/{task_id}/output", get(output))
        .route("/api/sessions/{id}/tasks/{task_id}/stop", post(stop))
}

fn private(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn visible(
    state: &AppState,
    principal: &ProductPrincipal,
    id: &str,
) -> Result<SessionMeta, StatusCode> {
    state
        .hub
        .session_info(id)
        .filter(|_| session_is_visible(&state.hub, principal, id))
        .map(|info| info.meta)
        .ok_or(StatusCode::NOT_FOUND)
}

fn redact_child(state: &AppState, principal: &ProductPrincipal, tasks: &mut [TaskRow]) {
    for task in tasks {
        if let Some(child) = task.child_session_id.as_deref()
            && !session_is_visible(&state.hub, principal, child)
        {
            task.child_session_id = None;
            task.stop_capability = "none";
            task.output_capability = "none";
        }
    }
}

fn active(tasks: &[TaskRow]) -> (u32, u32, u32) {
    tasks.iter().filter(|task| task.status.is_active()).fold(
        (0_u32, 0_u32, 0_u32),
        |(any, workers, passive), task| {
            let worker = matches!(
                task.source,
                "native_acp"
                    | "tier_a_subagent"
                    | "direct_native_observed"
                    | "remote_claude_keeper"
            );
            (
                any.saturating_add(1),
                workers.saturating_add(u32::from(worker)),
                passive.saturating_add(u32::from(task.task_kind == Some("daemon"))),
            )
        },
    )
}

/// Refresh a session's ledger-backed background count without waiting for the
/// periodic observer. A failed load leaves the existing projection untouched.
pub(crate) async fn refresh_session_projection(
    state: &AppState,
    session_id: &str,
) -> Option<SessionMeta> {
    let info = state.hub.session_info(session_id)?;
    if let Ok(projection) = projection::load(state, &info.meta).await {
        let (active_count, active_workers, passive) = active(&projection.tasks);
        state.hub.project_unified_background_tasks(
            session_id,
            active_count,
            active_workers,
            passive,
            false,
        );
    }
    state.hub.session_info(session_id).map(|info| info.meta)
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    let meta = match visible(&state, &auth.principal, &id) {
        Ok(meta) => meta,
        Err(status) => return private(status),
    };
    let Ok(projection::Projection {
        tasks: mut items, ..
    }) = projection::load(&state, &meta).await
    else {
        return private(StatusCode::SERVICE_UNAVAILABLE);
    };
    redact_child(&state, &auth.principal, &mut items);
    if !auth.principal.can_mutate(meta.owner_user_id.as_deref()) {
        for task in &mut items {
            task.stop_capability = "none";
        }
    }
    let (active_count, worker_rows, _) = active(&items);
    let extra = state
        .hub
        .worker_background_level(&id)
        .saturating_sub(worker_rows);
    private(Json(json!({
        "session_id": id,
        "controller_boot_epoch": state.hub.boot_epoch(),
        "controller_watermark_seq": state.hub.task_watermark(&meta.id),
        "complete": state.store.is_some(),
        "active_count": active_count.saturating_add(extra),
        "unobserved_extra_count": extra,
        "items": items,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputQuery {
    offset: Option<u64>,
    max_bytes: Option<usize>,
}

async fn owned_command(
    state: &AppState,
    meta: &SessionMeta,
    task_id: &str,
) -> Result<crate::store::background_commands::BackgroundCommandRecord, StatusCode> {
    let command = task_id
        .strip_prefix("target_bg_command:")
        .ok_or(StatusCode::NOT_FOUND)?;
    let store = state
        .store
        .as_ref()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    store
        .background_command(&meta.id, command)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .filter(|row| row.owner_user_id == meta.owner_user_id.as_deref().unwrap_or("system"))
        .ok_or(StatusCode::NOT_FOUND)
}

pub async fn output(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path((id, task_id)): Path<(String, String)>,
    Query(query): Query<OutputQuery>,
) -> Response {
    let meta = match visible(&state, &auth.principal, &id) {
        Ok(meta) => meta,
        Err(status) => return private(status),
    };
    let command = match owned_command(&state, &meta, &task_id).await {
        Ok(row) => row,
        Err(status) => return private(status),
    };
    match background_commands::read_command(
        &state,
        &id,
        &command.command_id,
        query.offset.unwrap_or(0),
        query.max_bytes.unwrap_or(32_768),
        0,
        false,
    )
    .await
    {
        Ok(view) => output_response(&task_id, view),
        Err(_) => private(StatusCode::SERVICE_UNAVAILABLE),
    }
}

pub(super) fn output_response(task_id: &str, view: background_commands::ReadResult) -> Response {
    private(Json(json!({
        "task_id": task_id,
        "output": view.output,
        "next_offset": view.next_offset,
        "total_bytes": view.total_bytes,
        "truncated": view.truncated,
        "output_evicted": view.output_evicted,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopRequest {
    operation_id: String,
    expected_target: StopTarget,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopTarget {
    turn_seq: Option<i64>,
    delivery_worker_epoch: Option<String>,
    delivery_turn_id: Option<String>,
    assignment_generation: Option<u64>,
}

pub async fn stop(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path((id, task_id)): Path<(String, String)>,
    Json(request): Json<StopRequest>,
) -> Response {
    let meta = match visible(&state, &auth.principal, &id) {
        Ok(meta) => meta,
        Err(status) => return private(status),
    };
    if !auth.principal.can_mutate(meta.owner_user_id.as_deref()) {
        return private(StatusCode::FORBIDDEN);
    }
    if !crate::managed_calls::valid_id(&request.operation_id) {
        return private(StatusCode::BAD_REQUEST);
    }
    if task_id.starts_with("native_acp:") || task_id.starts_with("remote_claude_keeper:") {
        return stop_native_terminal(&state, &meta, &task_id, &request).await;
    }
    let stop = request.expected_target;
    if task_id.starts_with("target_bg_command:") {
        let command = match owned_command(&state, &meta, &task_id).await {
            Ok(command) => command,
            Err(status) => return private(status),
        };
        if stop.assignment_generation != Some(1)
            || !command.state.is_active()
            || !state.machine_control.machine_supports(
                &command.target_machine_id,
                crate::machine_protocol::BACKGROUND_COMMANDS_PROTOCOL_VERSION,
            )
        {
            return private(StatusCode::CONFLICT);
        }
        return match background_commands::stop_command(
            &state,
            &id,
            &command.command_id,
            "stopped from Tasks",
        )
        .await
        {
            Ok(record) => private(Json(json!({"status": record.state.as_str()}))),
            Err(_) => private((
                StatusCode::CONFLICT,
                Json(json!({"status":"not_delivered"})),
            )),
        };
    }
    if let Some((subagent_id, seq)) = task_id
        .strip_prefix("tier_b_durable:")
        .and_then(|id| id.rsplit_once(':'))
    {
        let (Some(turn_seq), Some(delivery_worker_epoch), Some(delivery_turn_id)) = (
            stop.turn_seq,
            stop.delivery_worker_epoch,
            stop.delivery_turn_id,
        ) else {
            return private((StatusCode::CONFLICT, Json(json!({"status": "stale"}))));
        };
        if seq.parse::<i64>() != Ok(turn_seq) {
            return private((StatusCode::CONFLICT, Json(json!({"status": "stale"}))));
        }
        let Some(store) = state.store.as_ref() else {
            return private(StatusCode::SERVICE_UNAVAILABLE);
        };
        let Ok(Some(record)) = store.subagent_session(&id, subagent_id).await else {
            return private(StatusCode::NOT_FOUND);
        };
        if record.owner_user_id != meta.owner_user_id.as_deref().unwrap_or("system")
            || !session_is_visible(&state.hub, &auth.principal, &record.child_session_id)
        {
            return private(StatusCode::NOT_FOUND);
        }
        let target = SubagentStopTarget {
            turn_seq,
            delivery_worker_epoch,
            delivery_turn_id,
        };
        return match super::subagents::stop_subagent_turn(
            &state,
            &id,
            subagent_id,
            &target,
            &request.operation_id,
        )
        .await
        {
            Ok(_) => private(Json(json!({"status": "accepted"}))),
            Err(error) => private((
                StatusCode::CONFLICT,
                Json(json!({"status": error.code, "error": error.message})),
            )),
        };
    }
    if let Some(call_id) = task_id.strip_prefix("managed_call:") {
        if stop.assignment_generation != Some(1) || !crate::managed_calls::valid_id(call_id) {
            return private(StatusCode::CONFLICT);
        }
        let Some(store) = &state.store else {
            return private(StatusCode::SERVICE_UNAVAILABLE);
        };
        let Ok(Some(call)) = store.managed_call(&id, call_id).await else {
            return private(StatusCode::NOT_FOUND);
        };
        if call.state != crate::managed_calls::lifecycle::State::Queued
            && !session_is_visible(&state.hub, &auth.principal, &call.child_session_id)
        {
            return private(StatusCode::NOT_FOUND);
        }
        if call.state.terminal() || call.cancel_requested_at_ms.is_some() {
            return private(StatusCode::CONFLICT);
        }
        return match super::managed_calls::cancel_call(&state, &id, call_id).await {
            Some(call) => private(Json(json!({ "status": call.state }))),
            None => private(StatusCode::CONFLICT),
        };
    }
    private(StatusCode::CONFLICT)
}

async fn stop_native_terminal(
    state: &AppState,
    meta: &SessionMeta,
    task_id: &str,
    request: &StopRequest,
) -> Response {
    let Ok(projection) = projection::load(state, meta).await else {
        return private(StatusCode::SERVICE_UNAVAILABLE);
    };
    let Some(target) = projection
        .tasks
        .into_iter()
        .find(|row| row.task_id == task_id)
        .and_then(|row| row.terminal_target)
        .filter(|target| {
            request.expected_target.delivery_worker_epoch.as_ref() == Some(&target.worker_epoch)
                && request.expected_target.assignment_generation
                    == Some(target.assignment_generation)
        })
    else {
        return private((StatusCode::CONFLICT, Json(json!({"status": "stale"}))));
    };
    let Some(runtime) = state.runtime_router.runtime(&meta.machine_id) else {
        return private(StatusCode::CONFLICT);
    };
    let scope = json!([meta.id, task_id, request.operation_id]);
    let command_id = format!(
        "cancel-native-terminal-{}",
        crate::admin::hex_sha256(scope.to_string().as_bytes())
    );
    let Ok(delivery) = runtime.start_cancel_acp_terminal(&meta.id, command_id, target) else {
        return private((
            StatusCode::CONFLICT,
            Json(json!({"status": "not_delivered"})),
        ));
    };
    match delivery.outcome().await.as_str() {
        "delivered" => private(Json(json!({"status": "accepted"}))),
        "not_delivered" => private((
            StatusCode::CONFLICT,
            Json(json!({"status": "not_delivered"})),
        )),
        _ => private((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status": "unknown"})),
        )),
    }
}

pub async fn observe(state: Arc<AppState>) {
    if state.store.is_none() {
        return;
    }
    let mut shutdown = state.shutdown.clone();
    let mut previous: HashMap<String, Vec<TaskRow>> = HashMap::new();
    let mut interval = tokio::time::interval(Duration::from_secs(2));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = shutdown.changed() => return,
            _ = interval.tick() => {}
        }
        observe_once(&state, &mut previous).await;
    }
}

async fn observe_once(state: &AppState, previous: &mut HashMap<String, Vec<TaskRow>>) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(ids) = store.active_task_session_ids().await else {
        return;
    };
    let live: HashSet<_> = ids.into_iter().collect();
    let candidates: HashSet<_> = live.iter().chain(previous.keys()).cloned().collect();
    for id in candidates {
        let Some(info) = state.hub.session_info(&id) else {
            previous.remove(&id);
            continue;
        };
        let Ok(projection) = projection::load(state, &info.meta).await else {
            continue;
        };
        // Only write when this poll proved an unretired incarnation dead.
        // Scope each update to that incarnation: retiring everything except
        // the sampled live worker could fence a new report racing this poll.
        for worker in projection.retirements {
            if let Err(error) = store.retire_worker_task_incarnation(&id, &worker).await {
                tracing::warn!(session = %id, worker = %worker, %error, "worker task retirement failed");
            }
        }
        let tasks = projection.tasks;
        let (active, workers, passive) = active(&tasks);
        let changed = previous.get(&id) != Some(&tasks);
        state
            .hub
            .project_unified_background_tasks(&id, active, workers, passive, changed);
        if live.contains(&id) {
            previous.insert(id, tasks);
        } else {
            previous.remove(&id);
        }
    }
}

pub(super) async fn watch_output(
    state: &AppState,
    principal: &ProductPrincipal,
    session: &str,
    task: &str,
) -> Result<(), String> {
    let meta = visible(state, principal, session).map_err(|_| "unknown session")?;
    let command = owned_command(state, &meta, task)
        .await
        .map_err(|_| "unknown task")?;
    if command.state == crate::store::background_commands::BackgroundCommandState::Running
        && state.machine_control.machine_supports(
            &command.target_machine_id,
            crate::machine_protocol::BACKGROUND_COMMAND_PROGRESS_PROTOCOL_VERSION,
        )
    {
        // A retained Machine remains a passive on-open read. A progress
        // lease is advisory and cannot wake or change the command.
        let _ = state
            .machine_control
            .background_command(
                &command.target_machine_id,
                crate::machine_protocol::background_command::Command::WatchProgress {
                    command_id: command.command_id,
                    session_id: session.to_owned(),
                },
                Duration::from_secs(2),
            )
            .await;
    }
    Ok(())
}

pub(super) async fn report_output(
    state: &AppState,
    machine: &str,
    session: &str,
    command: &str,
    total_bytes: u64,
    output_evicted: bool,
) {
    let Some(info) = state.hub.session_info(session) else {
        return;
    };
    let task = format!("target_bg_command:{command}");
    if let Ok(command) = owned_command(state, &info.meta, &task).await
        && command.target_machine_id == machine
    {
        state
            .hub
            .task_output_available(session.to_owned(), task, total_bytes, output_evicted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Status;
    use crate::remote_runtime::RemoteRuntime;
    use crate::runtime_wire::worker_task::{self, Report};
    use crate::server::peer_notices::tests as fixtures;

    fn report() -> Report {
        serde_json::from_value(json!({
            "source": "direct_native_observed",
            "owner": "native",
            "tasks": [{
                "entity_type": "tool", "task_id": "preview", "status": "running",
                "task_kind": "daemon",
                "title": "Temporary preview", "assignment_generation": null, "outcome": null
            }],
            "observed_at_ms": 100,
            "fresh": true
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn session_tasks_projection_only_interrupts_provably_dead_workers() {
        let fixture = fixtures::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        for (index, (connected, status, snapshot, freshness)) in [
            (
                true,
                Status::Running,
                Some(("new", "running")),
                "unreported",
            ),
            (true, Status::Exited, None, "unreported"),
            (true, Status::Interrupted, None, "unreported"),
            (true, Status::Exited, Some(("old", "exited")), "unreported"),
            (false, Status::Exited, None, "stale"),
            (false, Status::Running, Some(("new", "running")), "stale"),
            (true, Status::Starting, None, "stale"),
            (true, Status::Crashed, None, "stale"),
            (true, Status::Exited, Some(("old", "starting")), "stale"),
            (true, Status::Interrupted, Some(("old", "crashed")), "stale"),
            (true, Status::Running, Some(("old", "running")), "live"),
            (true, Status::Busy, Some(("old", "busy")), "live"),
            (true, Status::Running, Some(("old", "draining")), "live"),
        ]
        .into_iter()
        .enumerate()
        {
            let id = format!("projection-{index}");
            fixture.add(&id, "antigravity", false).await;
            state.hub.set_status(&id, status, None);
            assert!(
                store
                    .observe_worker_tasks(&id, "old", 1, &report())
                    .await
                    .unwrap()
            );
            let workers = snapshot
                .map(|(epoch, worker_status)| {
                    let mut worker = fixtures::worker(&id, worker_status);
                    worker.worker_epoch = epoch.into();
                    worker
                })
                .into_iter()
                .collect();
            let runtime = RemoteRuntime::for_test(state.hub.clone(), workers);
            if connected {
                runtime.connect_for_test();
            }
            state.runtime_router.install("hawk".into(), runtime);
            let meta = state.hub.session_info(&id).unwrap().meta;
            let projected = projection::load(state, &meta).await.unwrap();
            assert_eq!(projected.tasks.len(), 1, "case {index}");
            let row = &projected.tasks[0];
            let expected = if freshness == "unreported" {
                worker_task::Status::Interrupted
            } else {
                worker_task::Status::Running
            };
            assert_eq!(row.status, expected, "case {index}");
            assert_eq!(
                row.result_delivery,
                if matches!(
                    status,
                    Status::Exited | Status::Interrupted | Status::Crashed
                ) {
                    "unknown"
                } else {
                    "delivered"
                },
                "case {index}"
            );
            assert_eq!(row.reporting_freshness, freshness, "case {index}");
            let count = u32::from(expected.is_active());
            assert_eq!(
                active(&projected.tasks),
                (count, count, count),
                "case {index}"
            );
            assert_eq!(
                projected.retirements.contains("old"),
                count == 0,
                "case {index}"
            );
            // GET /tasks is passive even when the projection proves retirement.
            assert!(!store.worker_task_observations(&id).await.unwrap()[0].worker_exited);
        }
    }

    #[tokio::test]
    async fn session_tasks_count_passive_daemons_separately_without_releasing_worker_pins() {
        let fixture = fixtures::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let id = "passive-daemon";
        fixture.add(id, "antigravity", false).await;
        state.hub.set_status(id, Status::Running, None);
        let mut worker = fixtures::worker(id, "running");
        worker.background_tasks = Some(0);
        worker.reports_worker_pins = true;
        let epoch = worker.worker_epoch.clone();
        state.hub.observe_worker_background_snapshot(&worker);
        let runtime = RemoteRuntime::for_test(state.hub.clone(), vec![worker]);
        runtime.connect_for_test();
        state.runtime_router.install("hawk".into(), runtime);
        let counts = |meta: &SessionMeta| {
            (
                meta.background_tasks,
                meta.passive_background_tasks,
                meta.worker_pinned,
            )
        };
        let mut report = report();
        assert!(
            store
                .observe_worker_tasks(id, &epoch, 1, &report)
                .await
                .unwrap()
        );
        let mut previous = HashMap::new();
        observe_once(state, &mut previous).await;
        assert_eq!(
            counts(&state.hub.session_info(id).unwrap().meta),
            (1, 1, true)
        );
        assert_eq!(previous[id][0].task_kind, Some("daemon"));
        assert_eq!(previous[id][0].status, worker_task::Status::Running);

        report.tasks.push(
            serde_json::from_value(json!({
                "entity_type": "tool", "task_id": "timer", "status": "running",
                "title": "Reminder", "task_kind": "timer",
                "assignment_generation": null, "outcome": null
            }))
            .unwrap(),
        );
        assert!(
            store
                .observe_worker_tasks(id, &epoch, 2, &report)
                .await
                .unwrap()
        );
        let meta = refresh_session_projection(state, id).await.unwrap();
        assert_eq!(counts(&meta), (2, 1, true));

        report.tasks[1].status = worker_task::Status::Done;
        assert!(
            store
                .observe_worker_tasks(id, &epoch, 3, &report)
                .await
                .unwrap()
        );
        observe_once(state, &mut previous).await;
        assert_eq!(
            counts(&state.hub.session_info(id).unwrap().meta),
            (1, 1, true)
        );
        report.tasks[0].status = worker_task::Status::Stopped;
        assert!(
            store
                .observe_worker_tasks(id, &epoch, 4, &report)
                .await
                .unwrap()
        );
        state
            .hub
            .observe_worker_background_level(id, 0, Some(Some(0)));
        observe_once(state, &mut previous).await;
        assert_eq!(
            counts(&state.hub.session_info(id).unwrap().meta),
            (0, 0, false)
        );
    }

    #[tokio::test]
    async fn session_tasks_observer_retires_ghosts_and_clears_hub_count() {
        let fixture = fixtures::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        for (id, status) in [
            ("superseded", Status::Running),
            ("absent", Status::Exited),
            ("matching", Status::Running),
            ("crashed", Status::Crashed),
        ] {
            fixture.add(id, "antigravity", false).await;
            state.hub.set_status(id, status, None);
            assert!(
                store
                    .observe_worker_tasks(id, "old", 1, &report())
                    .await
                    .unwrap()
            );
        }
        assert!(
            store
                .observe_worker_tasks("matching", "new", 2, &report())
                .await
                .unwrap()
        );
        // Simulate the pre-fix table with two unretired incarnations.
        store
            .execute_for_test(
                "UPDATE session_worker_task_observations SET worker_exited = FALSE
             WHERE session_id = 'matching' AND worker_incarnation = 'old'",
            )
            .await
            .unwrap();
        let workers = ["superseded", "matching"].map(|id| {
            let mut worker = fixtures::worker(id, "running");
            worker.worker_epoch = "new".into();
            worker
        });
        let runtime = RemoteRuntime::for_test(state.hub.clone(), workers.into());
        state.runtime_router.install("hawk".into(), runtime.clone());
        state.hub.set_background_tasks("superseded", 0);
        state.hub.set_background_tasks("matching", 1);
        let count = |id| state.hub.session_info(id).unwrap().meta.background_tasks;
        let mut previous = HashMap::new();
        observe_once(state, &mut previous).await;
        assert_eq!(count("superseded"), 1);
        assert_eq!(count("absent"), 1);
        assert_eq!(count("matching"), 2);
        assert_eq!(count("crashed"), 1);
        runtime.connect_for_test();
        observe_once(state, &mut previous).await;
        assert_eq!(count("superseded"), 0);
        assert_eq!(count("absent"), 0);
        assert_eq!(count("matching"), 1);
        assert_eq!(count("crashed"), 1);
        for id in ["superseded", "absent"] {
            let rows = store.worker_task_observations(id).await.unwrap();
            assert!(rows[0].worker_exited);
            assert_eq!(rows[0].source_rev, 1);
            assert_eq!(previous[id][0].status, worker_task::Status::Interrupted);
        }
        for row in store.worker_task_observations("matching").await.unwrap() {
            assert_eq!(row.worker_exited, row.worker_incarnation == "old");
        }
        assert!(!store.worker_task_observations("crashed").await.unwrap()[0].worker_exited);
        let ids: HashSet<_> = store
            .active_task_session_ids()
            .await
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(
            ids,
            HashSet::from(["matching".to_owned(), "crashed".to_owned()])
        );

        let watermark = state.hub.task_watermark("superseded");
        observe_once(state, &mut previous).await;
        observe_once(state, &mut previous).await;
        assert!(!previous.contains_key("superseded"));
        assert!(!previous.contains_key("absent"));
        assert_eq!(state.hub.task_watermark("superseded"), watermark);
        assert_eq!(count("superseded"), 0);
        assert_eq!(count("absent"), 0);
    }
}
