//! Observe direct-native background work until its owner confirms settlement.

use agent_client_protocol::JsonRpcNotification;

use super::background_pins::{SessionActivity, Source, publish_background_tasks};
use super::{ClientState, observed_at_ms};
use crate::agent_sink::AgentSink;
use crate::provider::LaunchSpec;
use crate::runtime_wire::worker_task;

const DIRECT_NATIVE_ARG: &str = "--cowboy-execution-mode=direct-native";

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, JsonRpcNotification)]
#[notification(method = "_cowboy/direct_native_activity")]
#[serde(rename_all = "camelCase")]
pub(super) struct DirectNativeActivity {
    session_id: String,
    state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    known_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    background_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tasks: Option<Vec<DirectNativeTask>>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectNativeTask {
    entity_type: String,
    task_id: String,
    status: String,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task_kind: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    background_confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    due_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

impl DirectNativeTask {
    fn project(&self) -> Option<worker_task::Task> {
        use worker_task::{EntityType, Status, Task, TaskKind};

        if self.task_id.is_empty() || self.task_id.chars().take(257).count() > 256 {
            return None;
        }
        let status = match self.status.as_str() {
            "queued" => Status::Queued,
            "starting" => Status::Starting,
            "running" => Status::Running,
            "waiting_input" => Status::WaitingInput,
            "stopping" => Status::Stopping,
            "done" => Status::Done,
            "failed" => Status::Failed,
            "stopped" => Status::Stopped,
            "expired" => Status::Expired,
            "interrupted" => Status::Interrupted,
            _ => return None,
        };
        let task_kind = match self.task_kind.as_deref() {
            Some("timer") => Some(TaskKind::Timer),
            Some("cron") => Some(TaskKind::Cron),
            Some("command") => Some(TaskKind::Command),
            Some("daemon") => Some(TaskKind::Daemon),
            Some("subagent") => Some(TaskKind::Subagent),
            Some("workflow") => Some(TaskKind::Workflow),
            Some("swarm") => Some(TaskKind::Swarm),
            _ => None,
        };
        let started_at_ms = self.started_at_ms.filter(|&value| value > 0);
        let due_at_ms = self.due_at_ms.filter(|&value| {
            task_kind == Some(TaskKind::Timer)
                && value > 0
                && started_at_ms.is_none_or(|start| value >= start)
        });
        Some(Task {
            entity_type: match self.entity_type.as_str() {
                "terminal" => EntityType::Terminal,
                "subagent" => EntityType::Subagent,
                _ => EntityType::Tool,
            },
            task_id: self.task_id.clone(),
            assignment_generation: None,
            can_cancel_terminal: false,
            status,
            title: self.title.chars().take(240).collect(),
            outcome: self
                .outcome
                .as_ref()
                .map(|value| value.chars().take(240).collect()),
            task_kind,
            background_confirmed: self.background_confirmed,
            ended_at_ms: self.ended_at_ms.filter(|&end| {
                !status.is_active() && end > 0 && started_at_ms.is_none_or(|start| end >= start)
            }),
            started_at_ms,
            due_at_ms,
            detail: self
                .detail
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| value.chars().take(240).collect()),
        })
    }
}

pub(super) fn session_activity(spec: &LaunchSpec) -> SessionActivity {
    SessionActivity::new(
        spec.id == "antigravity" && spec.args.iter().any(|arg| arg == DIRECT_NATIVE_ARG),
    )
}

pub(super) fn handle(state: &ClientState, notification: &DirectNativeActivity) {
    observe(
        state.sink.as_ref(),
        &state.session_id,
        &mut state.activity.lock(),
        notification,
    );
}

fn observe(
    sink: &dyn AgentSink,
    session_id: &str,
    activity: &mut SessionActivity,
    notification: &DirectNativeActivity,
) {
    if !activity.direct_native {
        activity.logged_unexpected_direct_native.call_once(|| {
            tracing::warn!(
                session_id,
                native_session_id = %notification.session_id,
                "ignoring direct-native activity from a session without direct-native execution"
            );
        });
        return;
    }
    let pins = match notification.state.as_str() {
        "active" => notification.known_count.filter(|count| *count > 0),
        "idle" => Some(0),
        _ => return,
    };
    // The connection is dedicated to this worker. Only this proxy's report
    // can clear its pin; a prompt or another source reporting zero says
    // nothing about a native daemon. Legacy active frames remain unknown.
    activity.direct_native_background_tasks =
        notification.background_count.or(pins).unwrap_or_default();
    activity
        .pins
        .observe(session_id, Source::DirectNativeObserved, pins);
    publish_background_tasks(sink, session_id, activity);
    if let Some(entries) = &notification.tasks {
        sink.report_worker_tasks(
            session_id,
            worker_task::Report {
                source: worker_task::Source::DirectNativeObserved,
                owner: notification.session_id.clone(),
                tasks: entries
                    .iter()
                    .take(64)
                    .filter_map(DirectNativeTask::project)
                    .collect(),
                observed_at_ms: observed_at_ms(),
                fresh: true,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_model::{Event, SessionUsage, Status};
    use crate::core::{Hub, SessionOrigin};
    use crate::remote_runtime::RemoteRuntime;
    use crate::runtime_wire::{Frame, RuntimeEvent, WorkerState, read_frame, worker_pins_count};
    use crate::supervisor::Supervisor;
    use crate::worker::{RemoteSink, send_outbox, shared};
    use serde_json::{Value, json};
    use std::path::PathBuf;
    use std::sync::Arc;

    const SESSION: &str = "sess-1";

    struct LocalSink(Hub, parking_lot::Mutex<Vec<worker_task::Report>>);

    impl AgentSink for LocalSink {
        fn observe_local_worker_background(
            &self,
            session_id: &str,
            legacy: u32,
            pins: Option<u32>,
        ) {
            self.0
                .observe_worker_background_level(session_id, legacy, Some(pins));
        }
        fn report_worker_tasks(&self, session_id: &str, report: worker_task::Report) {
            assert_eq!(session_id, SESSION);
            self.1.lock().push(report);
        }
        fn push(&self, _: &str, _: Event) {
            panic!("pin publication must not add a transcript entry");
        }
        fn push_tagged(&self, id: &str, event: Event, _: Option<String>) {
            self.push(id, event);
        }
        fn set_status(&self, _: &str, _: Status, _: Option<String>) {}
        fn set_config_options(&self, _: &str, _: Value) {}
        fn set_agent_session_id(&self, _: &str, _: String) {}
        fn set_session_usage(&self, _: &str, _: SessionUsage) {}
        fn schedule_wakeup(&self, _: &str, _: i64, _: String) {}
        fn session_is_system(&self, _: &str) -> bool {
            false
        }
        fn broadcast_error(&self, _: Option<String>, _: String) {}
        fn requeue_prompt(&self, _: &str, _: String, _: Vec<Value>, _: Option<String>) {}
    }

    fn notification(state: &str) -> DirectNativeActivity {
        serde_json::from_value(json!({"sessionId": "native-session", "state": state})).unwrap()
    }

    fn launch_activity(id: &str, arg: &str) -> SessionActivity {
        session_activity(&LaunchSpec {
            id: id.to_owned(),
            command: String::new(),
            args: vec![arg.to_owned()],
            env: std::collections::HashMap::new(),
            remove_env: vec![],
            remove_env_prefixes: vec![],
            package_remove_env: std::collections::BTreeSet::new(),
            package_remove_env_prefixes: std::collections::BTreeSet::new(),
            acp_v2_required: false,
        })
    }

    fn controller_hub() -> Hub {
        let hub = Hub::new();
        hub.pin_test_runtime("antigravity=local");
        hub.create_local_session(
            SESSION.to_owned(),
            "antigravity".to_owned(),
            "/fixture".to_owned(),
            "direct-native".to_owned(),
            SessionOrigin::Api,
            false,
        );
        hub.set_status(SESSION, Status::Running, None);
        hub
    }

    fn local_sink() -> LocalSink {
        let (worker, _) = shared();
        let hub = controller_hub();
        hub.observe_worker_background_snapshot(&worker.snapshot());
        LocalSink(hub, parking_lot::Mutex::default())
    }

    #[test]
    fn direct_native_notification_pins_and_local_sink_delivers_unknown() {
        let sink = local_sink();
        let mut activity = launch_activity("antigravity", DIRECT_NATIVE_ARG);
        assert_eq!(activity.pins.total(), Some(0));
        assert_eq!(sink.0.worker_pins(SESSION), Some(0));

        observe(&sink, SESSION, &mut activity, &notification("active"));
        assert_eq!(activity.pins.total(), None);
        assert_eq!(sink.0.worker_pins(SESSION), None);
        assert_eq!(sink.0.worker_background_level(SESSION), 0);

        observe(&sink, SESSION, &mut activity, &notification("unknown"));
        assert_eq!(activity.pins.total(), None);
        observe(&sink, SESSION, &mut activity, &notification("idle"));
        assert_eq!(activity.pins.total(), Some(0));
        assert_eq!(sink.0.worker_pins(SESSION), Some(0));
    }

    #[test]
    fn direct_native_foreground_pins_do_not_become_background_activity() {
        let sink = local_sink();
        let mut activity = launch_activity("antigravity", DIRECT_NATIVE_ARG);
        let foreground = serde_json::from_value(json!({
            "sessionId": "native-session", "state": "active",
            "knownCount": 2, "backgroundCount": 0, "tasks": []
        }))
        .unwrap();
        observe(&sink, SESSION, &mut activity, &foreground);
        assert_eq!(
            sink.0.worker_pins(SESSION),
            Some(2),
            "recycling is still fenced"
        );
        assert_eq!(sink.0.worker_background_level(SESSION), 0);
        assert!(sink.1.lock().last().unwrap().tasks.is_empty());

        let mixed = serde_json::from_value(json!({
            "sessionId": "native-session", "state": "active",
            "knownCount": 2, "backgroundCount": 1,
            "tasks": [{
                "entityType": "terminal", "taskId": "cmd:async",
                "status": "running", "title": "Build", "taskKind": "command", "backgroundConfirmed": true
            }]
        }))
        .unwrap();
        observe(&sink, SESSION, &mut activity, &mixed);
        assert_eq!(sink.0.worker_pins(SESSION), Some(2));
        assert_eq!(sink.0.worker_background_level(SESSION), 1);
        assert_eq!(sink.1.lock().last().unwrap().tasks.len(), 1);
        assert!(sink.1.lock().last().unwrap().tasks[0].background_confirmed);
    }

    #[test]
    fn direct_native_idle_does_not_clear_another_background_source() {
        let sink = local_sink();
        let mut activity = launch_activity("antigravity", DIRECT_NATIVE_ARG);
        activity.pins.observe(SESSION, Source::NativeAcp, Some(2));
        observe(&sink, SESSION, &mut activity, &notification("active"));
        assert_eq!(activity.pins.total(), None);
        observe(&sink, SESSION, &mut activity, &notification("idle"));
        assert_eq!(activity.pins.total(), Some(2));
        assert_eq!(sink.0.worker_pins(SESSION), Some(2));
    }

    #[test]
    fn direct_native_exact_counts_fold_into_the_legacy_level_and_unknown_is_fail_closed() {
        let sink = local_sink();
        let mut activity = launch_activity("antigravity", DIRECT_NATIVE_ARG);
        activity.native_background_tasks = 2;
        activity.working_subagents = 1;
        activity.pins.observe(SESSION, Source::NativeAcp, Some(2));
        let exact: DirectNativeActivity = serde_json::from_value(json!({
            "sessionId": "native-session", "state": "active", "knownCount": 4,
        }))
        .unwrap();
        observe(&sink, SESSION, &mut activity, &exact);
        assert_eq!(activity.pins.total(), Some(6));
        assert_eq!(activity.direct_native_background_tasks, 4);
        assert_eq!(sink.0.worker_background_level(SESSION), 4);
        assert_eq!(sink.0.worker_pins(SESSION), Some(6));
        // Neither an omitted count, explicit null, nor an inconsistent
        // active/zero report may release the direct-native pin.
        for count in [None, Some(0)] {
            let mut unknown = notification("active");
            unknown.known_count = count;
            observe(&sink, SESSION, &mut activity, &unknown);
            assert_eq!(activity.direct_native_background_tasks, 0);
            assert_eq!(activity.pins.total(), None);
            assert_eq!(sink.0.worker_pins(SESSION), None);
            assert_eq!(sink.0.worker_background_level(SESSION), 2);
        }
        let explicit_null = serde_json::from_value(json!({
            "sessionId": "native-session", "state": "active", "knownCount": null,
        }))
        .unwrap();
        observe(&sink, SESSION, &mut activity, &explicit_null);
        assert_eq!(activity.pins.total(), None);

        let mut idle = notification("idle");
        idle.known_count = Some(99);
        observe(&sink, SESSION, &mut activity, &idle);
        assert_eq!(activity.direct_native_background_tasks, 0);
        assert_eq!(sink.0.worker_background_level(SESSION), 2);
        assert_eq!(sink.0.worker_pins(SESSION), Some(2));
        assert!(
            sink.1.lock().is_empty(),
            "absent membership is not an empty report"
        );
    }

    fn task_notification(
        state: &str,
        count: Option<u32>,
        entries: &[Value],
    ) -> DirectNativeActivity {
        serde_json::from_value(json!({
            "sessionId": "native-session",
            "state": state,
            "knownCount": count,
            "tasks": entries,
        }))
        .unwrap()
    }

    fn task_value(entity_type: &str, task_id: &str, status: &str) -> Value {
        json!({
            "entityType": entity_type,
            "taskId": task_id,
            "status": status,
            "title": "Task title",
        })
    }

    #[test]
    fn direct_native_task_metadata_is_optional_and_validated() {
        use worker_task::TaskKind;

        let project = |kind, start, due, detail: Option<String>| {
            let task = DirectNativeTask {
                entity_type: "tool".into(),
                task_id: "timer".into(),
                status: "running".into(),
                title: "Schedule".into(),
                outcome: None,
                task_kind: kind,
                background_confirmed: false,
                ended_at_ms: None,
                started_at_ms: start,
                due_at_ms: due,
                detail,
            };
            task.project().unwrap()
        };
        let long = "é".repeat(300);
        let timer = project(
            Some("timer".into()),
            Some(100),
            Some(200),
            Some(format!("  {long}  ")),
        );
        assert_eq!(timer.task_kind, Some(TaskKind::Timer));
        assert_eq!(timer.started_at_ms, Some(100));
        assert_eq!(timer.due_at_ms, Some(200));
        assert_eq!(timer.detail, Some("é".repeat(240)));

        for (name, kind) in [
            ("cron", Some(TaskKind::Cron)),
            ("command", Some(TaskKind::Command)),
            ("daemon", Some(TaskKind::Daemon)),
            ("subagent", Some(TaskKind::Subagent)),
            ("workflow", Some(TaskKind::Workflow)),
            ("swarm", Some(TaskKind::Swarm)),
            ("future_kind", None),
        ] {
            let task = project(Some(name.into()), Some(100), Some(200), Some("  ".into()));
            assert_eq!(task.task_kind, kind);
            assert_eq!(task.started_at_ms, Some(100));
            assert_eq!(task.due_at_ms, None);
            assert_eq!(task.detail, None);
        }
        for (start, due, expected_start, expected_due) in [
            (Some(-1), Some(200), None, Some(200)),
            (Some(0), Some(0), None, None),
            (Some(100), Some(99), Some(100), None),
            (Some(100), Some(-1), Some(100), None),
            (Some(100), Some(100), Some(100), Some(100)),
            (None, Some(100), None, Some(100)),
        ] {
            let task = project(Some("timer".into()), start, due, None);
            assert_eq!(task.started_at_ms, expected_start);
            assert_eq!(task.due_at_ms, expected_due);
        }
    }

    #[test]
    fn direct_native_task_metadata_decodes_camel_case_and_legacy_payloads() {
        let mut payload = task_value("tool", "id", "running");
        let legacy: DirectNativeTask = serde_json::from_value(payload.clone()).unwrap();
        let task = legacy.project().unwrap();
        assert_eq!(
            (
                task.task_kind,
                task.started_at_ms,
                task.due_at_ms,
                task.detail
            ),
            (None, None, None, None)
        );
        payload["taskKind"] = json!("timer");
        payload["startedAtMs"] = json!(100);
        payload["dueAtMs"] = json!(200);
        payload["detail"] = json!("  reminder  ");
        let task = serde_json::from_value::<DirectNativeTask>(payload)
            .unwrap()
            .project()
            .unwrap();
        assert_eq!(task.task_kind, Some(worker_task::TaskKind::Timer));
        assert_eq!(task.started_at_ms, Some(100));
        assert_eq!(task.due_at_ms, Some(200));
        assert_eq!(task.detail.as_deref(), Some("reminder"));
    }

    #[test]
    fn direct_native_task_projection_maps_states_and_replaces_membership_even_at_the_same_count() {
        use worker_task::{EntityType, Status as TaskStatus};

        let sink = local_sink();
        let mut activity = launch_activity("antigravity", DIRECT_NATIVE_ARG);
        let statuses = [
            ("queued", TaskStatus::Queued),
            ("starting", TaskStatus::Starting),
            ("running", TaskStatus::Running),
            ("waiting_input", TaskStatus::WaitingInput),
            ("stopping", TaskStatus::Stopping),
            ("done", TaskStatus::Done),
            ("failed", TaskStatus::Failed),
            ("stopped", TaskStatus::Stopped),
            ("expired", TaskStatus::Expired),
            ("interrupted", TaskStatus::Interrupted),
        ];
        let entries: Vec<_> = statuses
            .iter()
            .enumerate()
            .map(|(index, (status, _))| {
                task_value(
                    ["terminal", "subagent", "unknown"][index % 3],
                    &format!("task-{index}"),
                    status,
                )
            })
            .collect();
        observe(
            &sink,
            SESSION,
            &mut activity,
            &task_notification("active", Some(5), &entries),
        );
        {
            let reports = sink.1.lock();
            let [report] = reports.as_slice() else {
                panic!("expected one direct-native membership report");
            };
            assert_eq!(report.source, worker_task::Source::DirectNativeObserved);
            assert_eq!(report.owner, "native-session");
            assert!(report.fresh);
            assert!(report.observed_at_ms > 0);
            assert_eq!(report.tasks.len(), statuses.len());
            for (index, (task, (_, status))) in report.tasks.iter().zip(statuses).enumerate() {
                assert_eq!(task.status, status);
                assert_eq!(
                    task.entity_type,
                    [EntityType::Terminal, EntityType::Subagent, EntityType::Tool][index % 3]
                );
                assert_eq!(task.task_id, format!("task-{index}"));
                assert_eq!(task.title, "Task title");
                assert_eq!(task.assignment_generation, None);
                assert!(!task.can_cancel_terminal);
            }
        }

        observe(
            &sink,
            SESSION,
            &mut activity,
            &task_notification("active", Some(5), &[task_value("tool", "new", "running")]),
        );
        assert_eq!(sink.1.lock()[1].tasks[0].task_id, "new");
        assert_eq!(sink.0.worker_pins(SESSION), Some(5));
        // An unknown state is not a membership report, even with a payload.
        observe(
            &sink,
            SESSION,
            &mut activity,
            &task_notification("unknown", Some(0), &[]),
        );
        assert_eq!(sink.1.lock().len(), 2);
        observe(
            &sink,
            SESSION,
            &mut activity,
            &task_notification("idle", Some(0), &[]),
        );
        assert!(sink.1.lock()[2].tasks.is_empty());
        assert_eq!(sink.0.worker_pins(SESSION), Some(0));
    }

    #[test]
    fn direct_native_task_projection_bounds_rows_and_fields_without_clearing_unknown_pins() {
        let sink = local_sink();
        let mut activity = launch_activity("antigravity", DIRECT_NATIVE_ARG);
        let mut bounded = task_value("terminal", "bounded", "running");
        bounded["title"] = json!("界".repeat(300));
        bounded["outcome"] = json!("é".repeat(300));
        let mut entries = vec![
            task_value("terminal", "", "running"),
            task_value("tool", &"x".repeat(257), "done"),
            task_value("subagent", "unknown-state", "unknown"),
            bounded,
        ];
        entries.extend((4..70).map(|index| task_value("tool", &format!("task-{index}"), "done")));
        observe(
            &sink,
            SESSION,
            &mut activity,
            &task_notification("active", None, &entries),
        );
        let reports = sink.1.lock();
        let tasks = &reports[0].tasks;
        assert_eq!(tasks.len(), 61);
        assert_eq!(tasks[0].task_id, "bounded");
        assert_eq!(tasks[0].title.chars().count(), 240);
        assert_eq!(tasks[0].outcome.as_ref().unwrap().chars().count(), 240);
        assert_eq!(tasks.last().unwrap().task_id, "task-63");
        assert_eq!(activity.pins.total(), None);
        assert_eq!(sink.0.worker_pins(SESSION), None);
        assert_eq!(sink.0.worker_background_level(SESSION), 0);
    }

    #[test]
    fn direct_native_notifications_are_ignored_for_other_launches() {
        for (id, arg) in [
            ("claude-code", DIRECT_NATIVE_ARG),
            ("antigravity", "--cowboy-execution-mode=remote"),
            ("antigravity", "--cowboy-execution-mode=direct-native-extra"),
        ] {
            let sink = local_sink();
            let mut activity = launch_activity(id, arg);
            for _ in 0..2 {
                observe(&sink, SESSION, &mut activity, &notification("active"));
                assert!(activity.logged_unexpected_direct_native.is_completed());
            }
            observe(
                &sink,
                SESSION,
                &mut activity,
                &task_notification("active", Some(1), &[task_value("tool", "test", "running")]),
            );
            assert!(sink.1.lock().is_empty());
            assert_eq!(activity.pins.total(), Some(0));
            assert_eq!(sink.0.worker_pins(SESSION), Some(0));
        }
    }

    #[tokio::test]
    async fn direct_native_delayed_notification_keeps_hibernation_blocked_after_new_turn() {
        let (worker, _) = shared();
        let sink = RemoteSink {
            shared: Arc::clone(&worker),
        };
        let mut activity = launch_activity("antigravity", DIRECT_NATIVE_ARG);
        let hub = controller_hub();
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker.snapshot()]);
        let supervisor = Supervisor::new_remote(
            hub.clone(),
            PathBuf::from("/fixture"),
            0,
            Arc::clone(&runtime),
        );
        assert!(!worker.snapshot().has_worker_pins());

        sink.begin_turn(SESSION, "next-turn", "next-command", None)
            .unwrap();
        observe(&sink, SESSION, &mut activity, &notification("active"));
        activity.pins.observe(SESSION, Source::NativeAcp, Some(0));
        publish_background_tasks(&sink, SESSION, &mut activity);

        sink.end_turn(SESSION, Some("next-turn"), None, "end_turn".to_owned());
        sink.set_status(SESSION, Status::Running, None);
        let snapshot = worker.snapshot();
        assert_eq!(snapshot.state, WorkerState::Running);
        assert_eq!(snapshot.current_turn_id, None);
        assert_eq!(snapshot.background_tasks, Some(0));
        assert!(snapshot.has_worker_pins());
        runtime.connect_for_test();
        assert!(runtime.snapshot_native_test(snapshot).await);
        assert_eq!(
            supervisor.hibernate_session(SESSION),
            Err("session has background work in progress".to_owned())
        );
        assert_eq!(hub.worker_pins(SESSION), None);

        let mut frames = Vec::new();
        send_outbox(&worker, &mut frames, &mut 0).await.unwrap();
        let mut frames = frames.as_slice();
        assert!(matches!(
            read_frame(&mut frames).await.unwrap(),
            Some(Frame::WorkerEvent {
                event: RuntimeEvent::TurnStarted { .. },
                ..
            })
        ));
        let Some(Frame::WorkerEvent {
            event: RuntimeEvent::Update { update, .. },
            ..
        }) = read_frame(&mut frames).await.unwrap()
        else {
            panic!("expected the delayed pin update after the new turn started");
        };
        assert_eq!(worker_pins_count(&update), Some(None));

        observe(&sink, SESSION, &mut activity, &notification("idle"));
        assert_eq!(activity.pins.total(), Some(0));
        let snapshot = worker.snapshot();
        assert!(!snapshot.has_worker_pins());
        assert!(runtime.snapshot_native_test(snapshot).await);
        assert_eq!(hub.worker_pins(SESSION), Some(0));
    }
}
