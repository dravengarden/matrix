use super::*;

#[tokio::test(start_paused = true)]
async fn hibernation_covers_terminal_events_sent_during_stop_even_after_disconnect() {
    for state in [WorkerState::Exited, WorkerState::Crashed] {
        let (broker, _, mut worker_rx) = reconnecting_worker_fixture();
        let broker = Arc::new(broker);
        let mut idle = broker.snapshots().pop().unwrap();
        idle.state = WorkerState::Running;
        idle.current_turn_id = None;
        assert!(broker.update_snapshot(idle, 1));
        let (tx, mut rx) = mpsc::unbounded_channel();
        broker.install_controller(tx);
        while rx.try_recv().is_ok() {}
        while worker_rx.try_recv().is_ok() {}
        // Keep the stop waiting for the reaper while the worker flushes its
        // last event. This fake PID is outside the signed signal range.
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-1".into(), u32::MAX);
        let hibernate =
            broker.hibernate_session("sess-1".into(), "hibernate".into(), Some("epoch-1".into()));
        let flush = async {
            assert!(matches!(
                worker_rx.recv().await,
                Some(Frame::WorkerCommand {
                    command: WorkerCommand::Stop { .. },
                    ..
                })
            ));
            broker.handle_worker_event(
                "sess-1",
                1,
                "sess-1".into(),
                "epoch-1".into(),
                11,
                RuntimeEvent::Status {
                    state,
                    detail: (state == WorkerState::Crashed).then(|| {
                        "agent subprocess exited mid-session (signal: 15 (SIGTERM))".into()
                    }),
                },
                vec![],
            );
            assert!(matches!(
                rx.try_recv(),
                Ok(Frame::WorkerEvent {
                    runtime_seq: 11,
                    event: RuntimeEvent::Status {
                        state: WorkerState::Exited,
                        detail: None
                    },
                    ..
                })
            ));
            broker.remove_worker("sess-1", 1).unwrap();
            broker.direct_worker_pids.lock().remove("sess-1");
        };
        tokio::join!(hibernate, flush);
        let Frame::Snapshot { worker } = rx.try_recv().unwrap() else {
            panic!("missing confirmed exit")
        };
        assert_eq!(worker.last_runtime_seq, 11);
        assert_eq!(worker.state, WorkerState::Exited);
        assert_eq!(worker.exit_detail.as_deref(), Some("hibernated"));
        assert_eq!(worker.agent_session_id.as_deref(), Some("agent-1"));
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::CommandAck { accepted: true, .. })
        ));
    }
}

#[tokio::test]
async fn hibernation_never_stops_a_running_worker_with_native_work_or_prompt_ingress() {
    let (broker, _, mut worker_rx) = reconnecting_worker_fixture();
    let broker = Arc::new(broker);
    let mut idle = broker.snapshots().pop().unwrap();
    idle.state = WorkerState::Running;
    idle.current_turn_id = None;
    let (tx, mut rx) = mpsc::unbounded_channel();
    broker.install_controller(tx);
    for case in ["active", "cycle", "prompt"] {
        let mut snapshot = idle.clone();
        snapshot.native_cycle_active = case == "active";
        snapshot.native_cycle_id = (case == "cycle").then(|| "cycle".into());
        assert!(broker.update_snapshot(snapshot, 1));
        if case == "prompt" {
            let mut prompts = broker.dispatched_prompts.lock();
            assert!(prompts.mark_ingressed("sess-1", "prompt"));
            prompts.inc_core_queue("sess-1", "prompt");
        }
        while rx.try_recv().is_ok() {}
        while worker_rx.try_recv().is_ok() {}
        broker
            .hibernate_session("sess-1".into(), case.into(), None)
            .await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Frame::CommandAck {
                accepted: false,
                ..
            })
        ));
        assert!(worker_rx.try_recv().is_err());
        assert!(!broker.cancelled_sessions.lock().contains("sess-1"));
    }
}

#[tokio::test]
async fn hibernation_preserves_unrelated_failures_and_releases_signal_scope_on_abort() {
    let (broker, _, _worker_rx) = reconnecting_worker_fixture();
    let mut idle = broker.snapshots().pop().unwrap();
    idle.state = WorkerState::Running;
    idle.current_turn_id = None;
    assert!(broker.update_snapshot(idle, 1));
    let (_, reservation) = broker.reserve_hibernation("sess-1", None).unwrap();
    let mut event = RuntimeEvent::Status {
        state: WorkerState::Crashed,
        detail: Some("unexpected provider failure".into()),
    };
    broker.observe_hibernation_event("sess-1", 1, 11, &mut event);
    assert!(matches!(
        event,
        RuntimeEvent::Status {
            state: WorkerState::Crashed,
            ..
        }
    ));
    drop(reservation);
    let mut event = RuntimeEvent::Status {
        state: WorkerState::Crashed,
        detail: Some("agent subprocess exited mid-session (signal: 15 (SIGTERM))".into()),
    };
    broker.observe_hibernation_event("sess-1", 1, 12, &mut event);
    assert!(matches!(
        event,
        RuntimeEvent::Status {
            state: WorkerState::Crashed,
            ..
        }
    ));
}
