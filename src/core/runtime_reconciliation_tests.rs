use super::*;

#[test]
fn restore_rehydrates_folder_placements_into_the_live_tree() {
    let hub = Hub::new();
    hub.restore_session_folders(vec![crate::session_folders::SessionFolder {
        defaults: Default::default(),
        id: "f-a".to_owned(),
        owner_user_id: None,
        name: "A".to_owned(),
        parent: None,
        position: 0,
        project: None,
        trashed_at_ms: None,
    }]);
    let mut filed = restored_busy("filed");
    filed.folder_id = Some("f-a".to_owned());
    let mut loose = restored_busy("loose");
    loose.folder_id = Some("f-gone".to_owned());
    hub.restore_reconciling_runtime(vec![filed, loose]);
    let value = hub.sync_value("folders");
    assert_eq!(value["folders"][0]["id"], "f-a");
    assert_eq!(value["placement"]["filed"], "f-a");
    // A placement into a vanished folder degrades to the root.
    assert!(value["placement"].get("loose").is_none());
}

#[test]
fn a_restored_session_remembers_its_owner_turn_through_a_clear() {
    let chunk = |seq: u64, cmid: Option<&str>| {
        let mut update = serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"go"}});
        crate::prompt_origin::apply_prompt_origin(
            &mut update,
            &crate::prompt_origin::origin_from_cmid(cmid),
        );
        Envelope {
            session_id: "remembered".to_owned(),
            seq,
            event: Event::Update { update },
            cmid: cmid.map(str::to_owned),
        }
    };
    let hub = Hub::new();
    let mut restored = restored_busy("remembered");
    restored.log = vec![
        chunk(7, Some("cmid-1")),
        chunk(8, None),
        chunk(9, Some("call-notice:call-1")),
    ];
    restored.event_count = 3;
    restored.next_seq = 10;
    hub.restore_reconciling_runtime(vec![restored]);
    let turn = |hub: &Hub| {
        hub.newest_in_retained_log("remembered", crate::prompt_origin::newest_owner_turn)
            .unwrap()
            .newest_match
    };
    // The send's two blocks are one turn, anchored at its first; the notice
    // after it is not a turn.
    assert_eq!(turn(&hub), Some(7));
    // Clearing the transcript keeps what the budget was counted against.
    hub.clear_transcript("remembered");
    assert_eq!(turn(&hub), Some(7));
    // A person's next send is the next turn, and live pushes track it.
    let next = chunk(10, Some("cmid-2"));
    hub.push_tagged("remembered", next.event, next.cmid);
    assert_eq!(turn(&hub), hub.last_event_seq("remembered"));
}

#[test]
fn a_send_cut_by_the_restored_tail_is_left_to_durable_history() {
    let chunk = |seq: u64, cmid: Option<&str>| {
        let mut update = serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"go"}});
        crate::prompt_origin::apply_prompt_origin(
            &mut update,
            &crate::prompt_origin::origin_from_cmid(cmid),
        );
        Envelope {
            session_id: "cut".to_owned(),
            seq,
            event: Event::Update { update },
            cmid: cmid.map(str::to_owned),
        }
    };
    let hub = Hub::new();
    let mut restored = restored_busy("cut");
    // The send began at 7, before the restored tail.
    restored.log = vec![chunk(8, None), chunk(9, Some("call-notice:call-1"))];
    restored.reached_start = false;
    restored.event_count = 9;
    restored.next_seq = 10;
    hub.restore_reconciling_runtime(vec![restored]);
    let scan = hub
        .newest_in_retained_log("cut", crate::prompt_origin::newest_owner_turn)
        .unwrap();
    assert_eq!(scan.newest_match, None, "the fragment is no anchor");
    assert_eq!(scan.first_seq, Some(8));
    assert!(!scan.whole);
}

#[test]
fn worker_replays_do_not_reset_the_idle_clock() {
    let hub = Hub::new();
    let mut idle = restored_busy("idle");
    idle.meta.status = Status::Exited;
    idle.last_event_at_ms = Some(now_ms() - 2 * 60 * 60 * 1000);
    hub.restore_with_workers(vec![idle], &[]);
    let long = std::time::Duration::from_secs(7_000);
    // A reconnect re-asserts status and replays worker metadata.
    hub.set_status("idle", Status::Running, None);
    hub.push(
        "idle",
        Event::Update {
            update: serde_json::json!({"sessionUpdate": "available_commands_update", "availableCommands": []}),
        },
    );
    assert!(hub.session_idle_for("idle").unwrap() >= long);
    // Agent output is real use.
    hub.push(
        "idle",
        Event::Update {
            update: serde_json::json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}}),
        },
    );
    assert!(hub.session_idle_for("idle").unwrap() < std::time::Duration::from_secs(5));
    for kind in crate::core::NON_ACTIVITY_SESSION_UPDATES {
        assert!(crate::core::NON_ACTIVITY_SESSION_UPDATES_SQL.contains(&format!("'{kind}'")));
    }
    assert_eq!(
        crate::core::NON_ACTIVITY_SESSION_UPDATES_SQL
            .matches('\'')
            .count(),
        2 * crate::core::NON_ACTIVITY_SESSION_UPDATES.len()
    );
}

#[test]
fn restore_keeps_measuring_idle_time_from_the_newest_durable_event() {
    let hub = Hub::new();
    let mut idle = restored_busy("idle");
    idle.meta.status = Status::Exited;
    idle.last_event_at_ms = Some(now_ms() - 2 * 60 * 60 * 1000);
    let mut unknown = restored_busy("unknown");
    unknown.meta.status = Status::Exited;
    let mut future = restored_busy("future");
    future.meta.status = Status::Exited;
    future.last_event_at_ms = Some(now_ms() + 60_000);
    hub.restore_with_workers(vec![idle, unknown, future], &[]);
    let idle_for = hub.session_idle_for("idle").unwrap();
    assert!(
        idle_for >= std::time::Duration::from_secs(7_190),
        "{idle_for:?}"
    );
    assert!(
        idle_for <= std::time::Duration::from_secs(7_300),
        "{idle_for:?}"
    );
    // No record, or a clock ahead of ours, conservatively means just active.
    assert!(hub.session_idle_for("unknown").unwrap() < std::time::Duration::from_secs(5));
    assert!(hub.session_idle_for("future").unwrap() < std::time::Duration::from_secs(5));
}

pub(super) fn restored_busy(id: &str) -> RestoredSession {
    RestoredSession {
        meta: SessionMeta {
            active_agent_no: 1,
            agent_count: 1,
            continued_from: None,
            handoff_resumed: false,
            forked_from: None,
            parent_session_id: None,
            sidebar_parent_id: None,
            trashed_with: None,
            trash_kept: false,
            parent_relation: None,
            delegation_task_id: None,
            startup_failed: false,
            history_unavailable: None,
            sidebar_detached: false,
            trigger: None,
            id: id.to_owned(),
            created_at_ms: None,
            provider: "codex".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".to_owned(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp".to_owned(),
            title: "test".to_owned(),
            status: Status::Busy,
            origin: SessionOrigin::Web,
            agent_session_id: Some("agent-1".to_owned()),
            paused: false,
            closing: false,
            system: false,
            subagent_parent_id: None,
            subagent_policy: None,
            swarm_id: None,
            swarm_coordinator_id: None,
            swarm_member_id: None,
            swarm_member_name: None,
            swarm_policy: None,
            workflow_id: None,
            workflow_parent_id: None,
            workflow_agent_id: None,
            workflow_agent_policy: None,
            context_used: 0,
            context_size: 0,
            usage: None,
            awaiting: None,
            attention: Default::default(),
            background_tasks: 0,
            passive_background_tasks: 0,
            worker_pinned: false,
            supports_current_turn: false,
            btw: None,
            wrap_up_steering: false,
            recoverable_live_worker: false,
            provider_update: None,
            provider_update_available: None,
            resource_wait: None,
            resource_wait_kind: None,
            resource_wait_action: None,
            prompts_held_mark: None,
            next_schedule_ms: None,
            owner_user_id: None,
            owner_username: None,
            trashed_at_ms: None,
        },
        log: Vec::new(),
        event_count: 0,
        reached_start: true,
        next_seq: 0,
        queue: Vec::new(),
        drafts: Vec::new(),
        config_options: None,
        config_preferences: serde_json::json!({}),
        mobile_review_state: serde_json::Value::Null,
        folder_id: None,
        last_event_at_ms: None,
    }
}

pub(super) fn worker_snapshot(session_id: &str, worker_epoch: &str) -> WorkerSnapshot {
    WorkerSnapshot {
        agent_no: None,
        session_id: session_id.to_owned(),
        worker_epoch: worker_epoch.to_owned(),
        generation: "gen-1".to_owned(),
        executable: None,
        launch: None,
        state: WorkerState::Busy,
        agent_session_id: Some("agent-1".to_owned()),
        native_thread_materialized: None,
        current_turn_id: Some("turn-1".to_owned()),
        supports_current_turn: false,
        btw: None,
        wrap_up_steering: false,
        delivery_controls: crate::runtime_wire::DeliveryControls::default(),
        supports_subagent_cancel: false,
        last_runtime_seq: 7,
        pending_permissions: Vec::new(),
        config_options: None,
        context_used: None,
        context_size: None,
        pending_prompt_count: 0,
        drain_requested: false,
        exit_detail: None,
        background_tasks: None,
        reports_worker_pins: false,
        worker_pinned_background_tasks: None,
        native_cycle_id: None,
        native_cycle_active: false,
        incarnation: None,
        account_unit: None,
        uncertain_effect: None,
        crashed_drain_active: false,
    }
}

fn pending(id: &str, text: &str, cmid: &str) -> QueuedMessage {
    QueuedMessage {
        id: id.to_owned(),
        text: text.to_owned(),
        content: Vec::new(),
        cmid: Some(cmid.to_owned()),
        schedule: None,
        origin: None,
        initiator: None,
        explicit: None,
    }
}

#[test]
fn placeholder_cannot_settle_restored_busy_turn() {
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![restored_busy("session-1")]);

    assert_eq!(hub.status("session-1"), Some(Status::Busy));
    assert!(!hub.accept_runtime_snapshot(&worker_snapshot("session-1", "broker-session-1"), false));
    assert_eq!(hub.status("session-1"), Some(Status::Busy));

    assert_eq!(
        hub.finalize_runtime_reconciliation(),
        vec!["session-1".to_owned()]
    );
    assert_eq!(hub.status("session-1"), Some(Status::Interrupted));
    assert!(hub.finalize_runtime_reconciliation().is_empty());
}

#[test]
fn connected_worker_adopts_restored_busy_turn() {
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![restored_busy("session-2")]);

    assert!(hub.accept_runtime_snapshot(&worker_snapshot("session-2", "worker-epoch-2"), false));
    assert!(hub.finalize_runtime_reconciliation().is_empty());
    assert_eq!(hub.status("session-2"), Some(Status::Busy));
}

#[test]
fn idle_worker_cannot_silently_settle_a_restored_busy_turn() {
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![restored_busy("session-idle")]);
    let mut idle = worker_snapshot("session-idle", "worker-epoch-idle");
    idle.state = WorkerState::Running;
    idle.current_turn_id = None;

    assert!(hub.accept_runtime_snapshot(&idle, false));
    assert_eq!(hub.status("session-idle"), Some(Status::Interrupted));
    assert!(!hub.session_has_in_flight_prompt("session-idle"));
    let (log, _) = hub.snapshot("session-idle").expect("snapshot");
    assert!(log.iter().any(|envelope| matches!(
        envelope.event,
        Event::Lifecycle {
            status: Status::Interrupted,
            ..
        }
    )));
    hub.project_runtime_status("session-idle", Status::Running, None);
    assert_eq!(hub.status("session-idle"), Some(Status::Interrupted));
    assert!(hub.finalize_runtime_reconciliation().is_empty());
}

#[test]
fn restore_heals_a_preference_retired_by_the_persisted_option_snapshot() {
    let health = Arc::new(PersistenceHealth::default());
    let (sink, mut rx) = StoreSink::channel(4, health);
    let hub = Hub::with_store(Some(sink));
    let mut restored = restored_busy("session-stale-config");
    restored.config_preferences = serde_json::json!({
        "model": "gpt-5.3-codex-spark",
        "reasoning_effort": "max",
    });
    restored.config_options = Some(serde_json::json!([
        {
            "id": "model",
            "currentValue": "gpt-5.3-codex-spark",
            "options": [{"value": "gpt-5.3-codex-spark"}],
        },
        {
            "id": "reasoning_effort",
            "currentValue": "low",
            "options": [
                {"value": "low"},
                {"value": "medium"},
                {"value": "high"},
                {"value": "xhigh"},
            ],
        },
    ]));

    hub.restore_reconciling_runtime(vec![restored]);

    assert_eq!(
        hub.config_preferences("session-stale-config")
            .and_then(|value| value.get("reasoning_effort").cloned()),
        Some(serde_json::json!("low"))
    );
    assert!(matches!(
        rx.try_recv(),
        Ok(StoreWrite::UpdateConfigPreferences {
            session_id,
            preferences,
        }) if session_id == "session-stale-config"
            && preferences["reasoning_effort"] == serde_json::json!("low")
    ));
}

#[test]
fn immediate_restore_does_not_treat_broker_placeholder_as_live_owner() {
    let hub = Hub::new();
    hub.restore_with_workers(
        vec![restored_busy("session-3")],
        &[worker_snapshot("session-3", "broker-session-3")],
    );

    assert_eq!(hub.status("session-3"), Some(Status::Interrupted));
}

#[test]
fn restore_discards_retired_continuations_but_keeps_user_work() {
    let hub = Hub::new();
    let mut restored = restored_busy("session-4");
    restored.queue = vec![
        pending("q1", "legacy queue continuation", "__cont__old"),
        pending("q2", "user queued message", "user-cmid"),
    ];
    restored.drafts = vec![
        pending("q3", "legacy draft continuation", "__cont__draft"),
        pending("q4", "user draft", "draft-cmid"),
    ];

    hub.restore_with_workers(vec![restored], &[]);

    assert_eq!(hub.status("session-4"), Some(Status::Interrupted));
    let Some(Outbound::SyncPatch { value, .. }) = hub.queue_resync("session-4") else {
        panic!("queue resync missing");
    };
    assert_eq!(value["queue"].as_array().unwrap().len(), 1);
    assert_eq!(value["queue"][0]["text"], "user queued message");
    assert_eq!(value["drafts"].as_array().unwrap().len(), 1);
    assert_eq!(value["drafts"][0]["text"], "user draft");
}

#[test]
fn a_restored_turn_waits_for_its_own_machine_before_it_is_judged() {
    // 2026-11-17: OVH was replaced with the Controller and reconnected after
    // the grace; its surviving turns were reported cut off. A Machine that has
    // not settled keeps its sessions pending, and a later snapshot adopts them.
    let hub = Hub::new();
    let mut late = restored_busy("session-late");
    late.meta.machine_id = "ovh".to_owned();
    let mut gone = restored_busy("session-gone");
    gone.meta.machine_id = "ovh".to_owned();
    hub.restore_reconciling_runtime(vec![late, restored_busy("session-hawk")]);
    hub.restore_reconciling_runtime(vec![gone]);

    assert_eq!(
        hub.finalize_settled_runtime_reconciliation(|machine| machine == "hawk"),
        vec!["session-hawk".to_owned()]
    );
    assert_eq!(hub.status("session-late"), Some(Status::Busy));
    assert!(hub.runtime_reconciliation_pending());

    assert!(
        hub.accept_runtime_snapshot(&worker_snapshot("session-late", "worker-epoch-late"), false)
    );
    assert!(
        hub.finalize_settled_runtime_reconciliation(|machine| machine == "hawk")
            .is_empty()
    );
    assert_eq!(hub.status("session-late"), Some(Status::Busy));

    // Once its Machine settled without the worker, the turn is genuinely lost.
    assert_eq!(
        hub.finalize_settled_runtime_reconciliation(|_| true),
        vec!["session-gone".to_owned()]
    );
    assert_eq!(hub.status("session-late"), Some(Status::Busy));
    assert_eq!(hub.status("session-gone"), Some(Status::Interrupted));
    assert!(!hub.runtime_reconciliation_pending());
}

#[test]
fn persisted_completion_only_settles_its_own_restored_turn() {
    for (id, newer, connected, expected) in [
        ("completed-live", false, true, Status::Running),
        ("completed-gone", false, false, Status::Exited),
        ("newer-live", true, true, Status::Interrupted),
        ("newer-gone", true, false, Status::Interrupted),
    ] {
        let hub = Hub::new();
        let mut restored = restored_busy(id);
        let chunk = || Event::Update {
            update: serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"go"}}),
        };
        let mut events = vec![
            chunk(),
            Event::TurnEnd {
                stop_reason: "end_turn".into(),
                usage: None,
            },
        ];
        if newer {
            events.push(chunk());
        }
        restored.log = events
            .into_iter()
            .enumerate()
            .map(|(i, event)| Envelope {
                session_id: id.into(),
                seq: i as u64 + 1,
                event,
                cmid: None,
            })
            .collect();
        restored.next_seq = restored.log.len() as u64 + 1;
        restored.event_count = restored.log.len() as u64;
        hub.restore_reconciling_runtime(vec![restored]);
        if connected {
            let mut idle = worker_snapshot(id, "epoch");
            idle.state = WorkerState::Running;
            idle.current_turn_id = None;
            assert!(hub.accept_runtime_snapshot(&idle, false));
        } else {
            hub.finalize_runtime_reconciliation();
        }
        assert_eq!(hub.status(id), Some(expected), "{id}");
    }
}

/// The restart is not blamed for a turn that had already stopped, but the
/// session waits for its owner as before.
#[test]
fn a_turn_stopped_before_the_restart_is_not_reported_as_cut_off() {
    let events = |stop: Option<&str>| {
        let prompt = Event::Update {
            update: serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"go"}}),
        };
        let end = stop.map(|reason| Event::TurnEnd {
            stop_reason: reason.into(),
            usage: None,
        });
        std::iter::once(prompt).chain(end)
    };
    for (stop, blamed) in [
        (None, true),
        (Some("cancelled"), false),
        (Some("refusal"), false),
        (Some("max_tokens"), false),
    ] {
        let hub = Hub::new();
        let mut restored = restored_busy("stopped");
        restored.log = events(stop)
            .zip(1..)
            .map(|(event, seq)| Envelope {
                session_id: "stopped".into(),
                seq,
                event,
                cmid: None,
            })
            .collect();
        restored.next_seq = restored.log.len() as u64 + 1;
        restored.event_count = restored.log.len() as u64;
        hub.restore_reconciling_runtime(vec![restored]);
        hub.finalize_runtime_reconciliation();
        assert_eq!(hub.status("stopped"), Some(Status::Interrupted), "{stop:?}");
        let (log, _) = hub.snapshot("stopped").unwrap();
        let detail = log.iter().rev().find_map(|entry| match &entry.event {
            Event::Lifecycle { detail, .. } => detail.clone(),
            _ => None,
        });
        assert_eq!(detail.unwrap().contains("cut off"), blamed, "{stop:?}");
    }
}

#[test]
fn failure_stop_reasons_are_not_positive_completion_evidence() {
    for reason in [
        "error",
        "refusal",
        "cancelled",
        "rate_limited",
        "max_tokens",
        "unknown",
    ] {
        assert!(!normal_turn_completion(reason), "{reason}");
    }
    for reason in ["end_turn", "EndTurn", "done"] {
        assert!(normal_turn_completion(reason), "{reason}");
    }
}

#[test]
fn model_idle_ignores_tool_progress_and_busy_heartbeats() {
    let hub = Hub::new();
    hub.restore_with_workers(vec![restored_busy("model-idle")], &[]);
    let id = "model-idle";
    assert!(hub.session_model_idle_for(id).is_none());
    for kind in [
        "agent_message_chunk",
        "agent_thought_chunk",
        "usage_update",
        "cowboy_cache_request_observed",
        "turn_end",
    ] {
        let old = std::time::Instant::now() - std::time::Duration::from_secs(600);
        hub.inner
            .sessions
            .lock()
            .get_mut(id)
            .unwrap()
            .last_model_activity = Some(old);
        for tool in ["tool_call", "tool_call_update"] {
            hub.push(
                id,
                Event::Lifecycle {
                    status: Status::Busy,
                    detail: None,
                },
            );
            hub.push(
                id,
                Event::Update {
                    update: serde_json::json!({"sessionUpdate": tool}),
                },
            );
        }
        assert_eq!(
            hub.inner
                .sessions
                .lock()
                .get(id)
                .unwrap()
                .last_model_activity,
            Some(old)
        );
        let event = if kind == "turn_end" {
            Event::TurnEnd {
                stop_reason: "EndTurn".into(),
                usage: None,
            }
        } else {
            Event::Update {
                update: serde_json::json!({"sessionUpdate": kind}),
            }
        };
        hub.push(id, event);
        assert!(hub.session_model_idle_for(id).unwrap() < std::time::Duration::from_secs(5));
    }
}

#[test]
fn a_stop_is_remembered_until_its_turn_ends_or_the_session_starts_anew() {
    let hub = Hub::new();
    hub.restore_reconciling_runtime(vec![restored_busy("s")]);
    let cut_off = || {
        let sessions = hub.inner.sessions.lock();
        hub.cut_off_by_restart(&sessions["s"])
    };
    hub.note_stop_asked("s");
    hub.record_restart_interruption("s");
    assert!(!cut_off(), "somebody had stopped the turn");
    hub.set_status("s", Status::Starting, None);
    assert!(!hub.is_stop_asked("s"));
    hub.set_status("s", Status::Busy, None);
    hub.record_restart_interruption("s");
    assert!(cut_off(), "that stop was for the turn before");

    // A later stop takes the right away again.
    hub.note_stop_asked("s");
    assert!(!cut_off());

    hub.set_status("s", Status::Running, None);
    hub.set_status("s", Status::Busy, None);
    hub.complete_turn("s");
    assert!(!hub.is_stop_asked("s"), "the turn ended");

    // Nothing runs, so there is nothing to remember.
    hub.set_status("s", Status::Running, None);
    hub.note_stop_asked("s");
    assert!(!hub.is_stop_asked("s"));
}

#[test]
fn whoever_goes_on_ends_an_earlier_stop() {
    let stopped = || {
        let hub = Hub::new();
        hub.restore_reconciling_runtime(vec![restored_busy("s")]);
        hub.note_stop_asked("s");
        hub.record_restart_interruption("s");
        let (tx, sent) = tokio::sync::mpsc::channel(4);
        hub.set_dispatch_tx(tx);
        assert!(hub.is_stop_asked("s"));
        (hub, sent)
    };
    let person = &crate::prompt_origin::RequestCaller::Person;

    let (hub, mut sent) = stopped();
    hub.submit("s", "go on".into(), vec![], Some("p".into()), person);
    assert!(sent.try_recv().is_ok());
    assert!(!hub.is_stop_asked("s"), "a prompt of a person");

    let (hub, _sent) = stopped();
    hub.lift_automatic_hold("s");
    assert!(!hub.is_stop_asked("s"), "a retry, or a turn that ended");

    // Pausing, or another report of the interruption, ends nothing.
    let (hub, _sent) = stopped();
    hub.set_paused("s", true);
    hub.set_status("s", Status::Interrupted, None);
    assert!(hub.is_stop_asked("s"));
}
