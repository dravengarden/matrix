use super::*;
use crate::machine_protocol::MachineEvent;
use crate::prompt_origin::RequestCaller;
use crate::runtime_wire::CoreCommand;
use crate::server::peer_notices::tests::fixture;

const ID: &str = "reclaimed";
const SIGTERM: &str = "agent subprocess exited mid-session (signal: 15 (SIGTERM))";
const NOTICE: &str = "session-notice:child:initial:child";

fn crashed(state: &Arc<AppState>) -> Arc<RemoteRuntime> {
    let mut meta = crate::store::fixtures::session(ID);
    meta.provider = "matrix-pi-openai".into();
    assert!(state.hub.project_persisted_session(meta));
    let snapshot = crate::server::peer_notices::tests::worker(ID, "crashed");
    let runtime = RemoteRuntime::for_test(state.hub.clone(), vec![snapshot]);
    runtime.connect_for_test();
    state.runtime_router.install("hawk".into(), runtime.clone());
    state.hub.set_status(ID, Status::Running, None);
    state
        .hub
        .set_status(ID, Status::Crashed, Some(SIGTERM.into()));
    state
        .session_maintenance
        .observe_capacity("hawk", MachineCapacity::default());
    runtime
}

#[tokio::test]
async fn reclaim_retry_waits_for_memory_then_delivers_the_returned_notice_once() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let _runtime = crashed(state);
    let hub = &state.hub;
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    let (tx, _commands) = tokio::sync::mpsc::unbounded_channel();
    let connection = state
        .machine_control
        .install("hawk".into(), "epoch".into(), true, 70, tx);
    let report = |bytes: u64| {
        state.machine_control.record_remote(
            &connection,
            MachineEvent::HostResources {
                resources: crate::machine_protocol::HostResources {
                    memory_total_bytes: 8 << 30,
                    memory_available_bytes: 4 << 30,
                    memory_headroom_bytes: Some(bytes),
                    swap_total_bytes: 0,
                    swap_free_bytes: 0,
                    load_1m_milli: 0,
                    cpu_count: 4,
                    disk_total_bytes: 100,
                    disk_available_bytes: 50,
                    uptime_seconds: 100,
                    agent_memory_bytes: None,
                    disk_low_watermark_bytes: None,
                    browser: None,
                },
                observed_at_ms: now_ms(),
            },
        );
    };
    report(0);
    assert!(hub.submit_peer_notice(ID, "child:initial:child", "done".into()));
    let dispatch = rx.try_recv().unwrap();
    assert!(!dispatch.explicit);
    let error = admit(state, ID).err().expect("memory admission refusal");
    assert!(error.contains("waiting for memory"), "{error}");
    retain_failed_dispatch(
        hub,
        ID.into(),
        dispatch.text,
        dispatch.content,
        dispatch.cmid,
        dispatch.origin,
        dispatch.initiator,
        &error,
        false,
    );
    drop(dispatch.ownership);
    hub.submit(
        ID,
        "later".into(),
        vec![],
        Some("later".into()),
        &RequestCaller::Person,
    );
    let tick = || {
        let _ = retry_waiting_sessions(state, &hub.session_list(), &Default::default());
    };
    tick();
    assert!(waiting(hub, ID).is_some());
    assert!(rx.try_recv().is_err());
    assert_eq!(hub.session_info(ID).unwrap().queue_count, 2);
    hub.set_paused(ID, true);
    report(3 << 30);
    tick();
    assert!(rx.try_recv().is_err());
    hub.set_paused(ID, false);
    tick();
    let retried = rx.try_recv().expect("memory recovered");
    assert_eq!(retried.cmid.as_deref(), Some(NOTICE));
    assert!(!retried.explicit);
    tick();
    assert!(rx.try_recv().is_err());
    assert_eq!(hub.session_info(ID).unwrap().queue_count, 1);
}

#[tokio::test]
async fn reclaim_retry_recovers_a_lost_wait_only_for_the_stranded_notice() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let _runtime = crashed(state);
    let hub = &state.hub;
    hub.set_paused(ID, true);
    assert!(hub.submit_peer_notice(ID, "child:initial:child", "done".into()));
    hub.submit(
        ID,
        "later".into(),
        vec![],
        Some("later".into()),
        &RequestCaller::Person,
    );
    restore_reclaim_waits(hub);
    assert!(!hub.clear_idle_resource_wait(ID));
    let row = hub.returned_dispatch_head(ID).expect("restored exact row");
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    assert!(hub.remove_queued_by_cmid(ID, NOTICE));
    hub.set_paused(ID, false);
    hub.retry_connected_head(ID, Some(&row));
    assert!(rx.try_recv().is_err());
    assert!(hub.returned_dispatch_head(ID).is_none());
    clear_wait(hub, ID);
    restore_reclaim_waits(hub);
    assert!(waiting(hub, ID).is_none());
}

#[tokio::test]
async fn reclaim_retry_explicit_agent_wake_relaunches_without_a_prompt_but_open_does_not() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let runtime = crashed(state);
    open_session_command(state, ID.into(), &RequestCaller::Person).unwrap();
    assert!(runtime.pending_for_test().is_empty());
    state
        .supervisor
        .set_wake_admission(Arc::new(|_| Err("Waiting for resources: full".into())));
    assert!(open_session_command(state, ID.into(), &RequestCaller::agent("planner")).is_err());
    assert_eq!(state.hub.status(ID), Some(Status::Crashed));
    assert!(runtime.pending_for_test().is_empty());
    state
        .supervisor
        .set_wake_admission(Arc::new(|_| Ok(Box::new(()))));
    open_session_command(state, ID.into(), &RequestCaller::agent("planner")).unwrap();
    assert_eq!(state.hub.status(ID), Some(Status::Starting));
    let commands = runtime.pending_for_test();
    assert!(commands.iter().any(
        |cmd| matches!(cmd, CoreCommand::EnsureSession {session} if session.session_id == ID)
    ));
    assert!(commands.iter().any(|cmd| matches!(cmd, CoreCommand::StopSession {command_id,..} if command_id.starts_with("reset-"))));
    assert!(
        !commands
            .iter()
            .any(|cmd| matches!(cmd, CoreCommand::Prompt { .. }))
    );
}

const MEMORY: &str = "waiting for memory";

/// How the turn ended after maintenance had read the sessions.
struct Ended {
    stopped: bool,
    detail: Option<&'static str>,
    waits_for: &'static str,
    goes: bool,
}

/// Maintenance reads the sessions first and comes to each of them later. What
/// interrupted a session in between holds its returned prompt all the same.
#[tokio::test]
async fn a_round_that_began_before_the_interruption_sends_no_returned_prompt() {
    const RESTART: Option<&str> = Some(crate::core::RESTART_DETAIL);
    let ended = |stopped, detail, waits_for, goes| Ended {
        stopped,
        detail,
        waits_for,
        goes,
    };
    for provider in ["claude-code", "codex"] {
        for case in [
            ended(true, RESTART, TARGET_WAIT_REASON, false),
            ended(true, None, TARGET_WAIT_REASON, false),
            ended(true, RESTART, MEMORY, false),
            ended(false, None, MEMORY, false),
            // Nothing but the restart ended the turn.
            ended(false, RESTART, TARGET_WAIT_REASON, true),
            ended(false, RESTART, MEMORY, true),
        ] {
            let of = format!(
                "{provider}, stopped {}, {:?}, {}",
                case.stopped, case.detail, case.waits_for
            );
            an_older_round_meets(provider, &case, &of).await;
        }
    }
}

async fn an_older_round_meets(provider: &str, case: &Ended, of: &str) {
    const WAKE: &str = "__wake__1";
    let fixture = fixture().await;
    let state = &fixture.state;
    let hub = &state.hub;
    let mut meta = crate::store::fixtures::session(ID);
    meta.provider = provider.into();
    meta.provider_account_id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let machine = meta.machine_id.clone();
    assert!(hub.project_persisted_session(meta.clone()));
    let accounts = &state.accounts;
    provider_accounts::controls::start(accounts);
    provider_accounts::controls::set_start_gap(accounts, std::time::Duration::ZERO);
    provider_accounts::controls::machine_connects(accounts, &machine);
    let account = async {
        while account_parked(state, &meta) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let open = tokio::time::timeout(std::time::Duration::from_secs(10), account).await;
    assert!(open.is_ok(), "{of}: {:?}", waiting(hub, ID));
    clear_wait(hub, ID);
    let snapshot = crate::server::peer_notices::tests::worker(ID, "running");
    let runtime = RemoteRuntime::for_test(hub.clone(), vec![snapshot]);
    runtime.connect_for_test();
    state.runtime_router.install(machine.clone(), runtime);
    let capacity = MachineCapacity::default();
    (state.session_maintenance).observe_capacity(&machine, capacity);
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    hub.set_dispatch_tx(tx);

    // The turn runs while an automatic prompt that came back waits.
    hub.set_status(ID, Status::Busy, None);
    let _ = hub.submit_automatic(ID, "go on".into(), WAKE.into(), "schedule");
    wait_for_dispatch(hub, ID, case.waits_for, Some(WAKE));
    let earlier = hub.session_list();
    assert_eq!(earlier[0].status, Status::Busy);
    if case.stopped {
        hub.note_stop_asked(ID);
    }
    hub.set_status(ID, Status::Interrupted, case.detail.map(str::to_owned));
    if !case.goes {
        // The cancelled end arrives. A turn that was only cut off has none.
        hub.restored_turn_ended(ID, false);
        hub.end_turn(ID, None, false);
    }
    assert!(rx.try_recv().is_err(), "{of}: before the round");

    let _ = retry_waiting_sessions(state, &earlier, &Default::default());
    if !case.goes {
        assert!(rx.try_recv().is_err(), "{of}: the older round");
        // Others that let a waiting queue go on know no more than that round.
        let row = hub.returned_row_at_head(ID);
        assert!(row.is_some(), "{of}");
        hub.retry_connected_head(ID, row.as_deref());
        hub.retry_connected_wait(ID);
        hub.retry_resource_wait(ID);
        let _ = retry_waiting_sessions(state, &hub.session_list(), &Default::default());
        assert!(rx.try_recv().is_err(), "{of}: it left");
        let shown = waiting(hub, ID).map(|(_, reason)| reason);
        assert_eq!(shown.as_deref(), Some(wait_reason::STOPPED), "{of}");
        let (queue, _) = hub.queue_and_drafts(ID, |_| true).unwrap();
        hub.request_send_queued(ID, &queue[0].id, &RequestCaller::Person);
    } else if case.waits_for == MEMORY {
        // Only the return of the Machine lets a session go on that was busy.
        assert!(rx.try_recv().is_err(), "{of}: the older round");
        let _ = retry_waiting_sessions(state, &hub.session_list(), &Default::default());
    }
    let left = rx
        .try_recv()
        .unwrap_or_else(|_| panic!("{of}: it stays, {:?}", waiting(hub, ID)));
    assert_eq!(left.cmid.as_deref(), Some(WAKE), "{of}");
    assert_eq!(left.explicit, !case.goes, "{of}");
    let _ = retry_waiting_sessions(state, &hub.session_list(), &Default::default());
    assert!(rx.try_recv().is_err(), "{of}: only once");
}
