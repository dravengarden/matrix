use super::*;

fn authority(epoch: &str) -> Authority {
    let mut parent: crate::core::SessionMeta = serde_json::from_value(json!({
        "id":"parent", "provider":"claude-code", "machine_id":"ovh",
        "workspace_id":"cowboy", "cwd":"/runtime/session", "title":"MCP",
        "status":"running", "provider_version":"1.0.0",
        "provider_generation_digest":"generation"
    }))
    .unwrap();
    let binding = crate::execution_environment::fixture();
    let mut behavior = crate::provider::legacy_behavior("claude-code");
    behavior.execution = Some(cowboy_provider_sdk::ExecutionBehavior::JsonrpcV1 {
        executor_digests: [binding.decode().unwrap().environment.executor_digest].into(),
    });
    parent.provider_behavior = Some(behavior);
    parent.execution_binding = Some(binding);
    let worker = serde_json::from_value(json!({
        "session_id":parent.id,"worker_epoch":epoch,"generation":"build","state":"running",
        "launch":{"session_id":parent.id,"provider":parent.provider,
            "provider_version":parent.provider_version,"provider_generation_digest":parent.provider_generation_digest,
            "provider_behavior":parent.provider_behavior,"cwd":parent.cwd,"system":false,
            "generation":"build","execution_binding":parent.execution_binding}
    })).unwrap();
    Authority::for_worker("service-test", &parent, &worker).unwrap()
}

fn entry() -> GrantEntry {
    GrantEntry {
        grant: Grant {
            grant_id: "grant-test".into(),
            parent_session_id: "parent".into(),
            agent_api: true,
            agent_actions: true,
            mcp: true,
        },
        authority: authority("worker-one"),
        mcp_epoch: Some("policy-one".into()),
        installed_on: None,
        retry_after: None,
    }
}

#[test]
fn late_install_ack_requires_the_original_authority_epoch_and_connection() {
    let entry = entry();
    let current = (authority("worker-one"), Some("policy-one".into()));
    assert!(entry.accepts_installation(Some(&current), true, true));
    assert!(!entry.accepts_installation(Some(&current), false, true));
    assert!(!entry.accepts_installation(Some(&current), true, false));
    assert!(!entry.accepts_installation(None, true, true));
    assert!(!entry.accepts_installation(
        Some(&(authority("worker-two"), current.1.clone())),
        true,
        true
    ));
    assert!(!entry.accepts_installation(Some(&(current.0.clone(), None)), true, true));
    assert!(!entry.accepts_installation(
        Some(&(current.0, Some("policy-restored".into()))),
        true,
        true
    ));
}

/// A Clear fences the worker it discards for good, even when no
/// replacement starts; another worker is admitted; a Clear that failed
/// lifts only the fence it added; a fence persisted by a committed Clear
/// holds without any in-memory fence (after a Controller restart).
#[test]
fn a_cleared_worker_never_acts_again_and_failed_clears_lift_only_their_fence() {
    let fences = super::super::cleared_workers::ClearedWorkers::default();
    let (old, new) = (authority("worker-old"), authority("worker-new"));
    let admits = |authority: &Authority, persisted: &[String]| {
        fences.admits("parent", authority.worker_epoch(), persisted)
    };
    assert!(admits(&old, &[]));
    assert!(fences.fence("parent", old.worker_epoch()));
    assert!(!admits(&old, &[]), "the discarded worker is fenced");
    assert!(admits(&new, &[]));
    assert!(fences.admits("other", old.worker_epoch(), &[]));
    // A later Clear of the same worker adds nothing, so its failure lifts
    // nothing.
    assert!(!fences.fence("parent", old.worker_epoch()));
    // A failed Clear of another worker lifts only its own fence.
    assert!(fences.fence("parent", new.worker_epoch()));
    fences.lift("parent", new.worker_epoch());
    assert!(!admits(&old, &[]));
    assert!(admits(&new, &[]));
    fences.forget("parent");
    assert!(admits(&old, &[]));
    // After a restart only the persisted epochs remain, and they hold.
    assert!(!admits(&old, &["worker-old".to_owned()]));
    assert!(admits(&new, &["worker-old".to_owned()]));
}

#[tokio::test(start_paused = true)]
async fn reconnect_does_not_wait_for_or_accept_old_install_completions() {
    let mut entry = entry();
    let first = ConnectionToken::for_test("hawk", "first");
    let second = ConnectionToken::for_test("hawk", "second");
    let grant = entry.grant.clone();
    let check = |entry: &GrantEntry| {
        check_grant(
            Some(entry),
            &second,
            &grant,
            &entry.authority,
            true,
            entry.mcp_epoch.clone(),
        )
    };
    let old = GatewayRetry::begin(&mut entry.retry_after, &grant, first.clone()).unwrap();
    let new = GatewayRetry::begin(&mut entry.retry_after, &grant, second.clone()).unwrap();
    assert!(GatewayRetry::begin(&mut entry.retry_after, &grant, second.clone()).is_none());
    // Machine has installed the grant, but the Controller hasn't recorded its ack.
    let pending = check(&entry).unwrap_err();
    assert_eq!(
        error(pending, "not_submitted")["error"],
        json!({"code":"gateway_unavailable", "admission":"not_submitted"})
    );
    for acknowledged in [true, false] {
        assert!(
            GatewayRetry::finish(
                &mut entry.retry_after,
                &old,
                &mut entry.installed_on,
                acknowledged
            )
            .is_none()
        );
        assert!(entry.installed_on.is_none());
        assert!(GatewayRetry::begin(&mut entry.retry_after, &grant, second.clone()).is_none());
    }
    entry.installed_on = Some(first);
    assert_eq!(check(&entry), Err("gateway_unavailable"));
    GatewayRetry::finish(&mut entry.retry_after, &new, &mut entry.installed_on, true);
    assert_eq!(check(&entry), Ok(()));
    assert!(
        GatewayRetry::finish(&mut entry.retry_after, &old, &mut entry.installed_on, false)
            .is_none()
    );
    assert_eq!(check(&entry), Ok(()));
}

#[tokio::test(start_paused = true)]
async fn backoff_is_bounded_and_scoped_to_the_attempt_grant_and_connection() {
    let mut entry = entry();
    let first = ConnectionToken::for_test("hawk", "first");
    let second = ConnectionToken::for_test("hawk", "second");
    let slot = &mut entry.retry_after;
    let grant = &entry.grant;
    let original = GatewayRetry::begin(slot, grant, first.clone()).unwrap();
    for ms in [250, 500, 1000, 2000, 4000, 8000, 16000, 30000] {
        let active = if ms == 250 {
            original.clone()
        } else {
            GatewayRetry::begin(slot, grant, first.clone()).unwrap()
        };
        if ms != 250 {
            GatewayRetry::finish(slot, &original, &mut entry.installed_on, true);
            assert!(entry.installed_on.is_none());
        }
        let deadline = GatewayRetry::finish(slot, &active, &mut entry.installed_on, false).unwrap();
        assert_eq!(
            deadline - tokio::time::Instant::now(),
            Duration::from_millis(ms)
        );
        assert!(GatewayRetry::begin(slot, grant, first.clone()).is_none());
        if ms == 30000 {
            break;
        }
        tokio::time::advance(Duration::from_millis(ms)).await;
    }
    let fresh = GatewayRetry::begin(slot, grant, second.clone()).unwrap();
    let deadline = GatewayRetry::finish(slot, &fresh, &mut entry.installed_on, false).unwrap();
    assert_eq!(
        deadline - tokio::time::Instant::now(),
        Duration::from_millis(250)
    );
    let replacement = Grant {
        grant_id: "replacement".into(),
        ..grant.clone()
    };
    assert!(GatewayRetry::begin(slot, &replacement, second).is_some());
}

#[test]
fn pending_installation_never_masks_a_genuine_denial() {
    let entry = entry();
    let control = crate::machine_control::MachineControl::default();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let current = control.install("hawk".into(), "first".into(), false, 100, tx);
    let other = ConnectionToken::for_test("ovh", "first");
    let grant = &entry.grant;
    let mismatch = Grant {
        agent_actions: false,
        ..grant.clone()
    };
    let epoch = entry.mcp_epoch.clone();
    let worker = &entry.authority;
    let check =
        |connection: &ConnectionToken, grant: &Grant, authority: &Authority, admitted, epoch| {
            check_grant(Some(&entry), connection, grant, authority, admitted, epoch)
        };
    let denied = Err("permission_denied");
    assert_eq!(
        check_grant(None, &current, grant, worker, true, epoch.clone()),
        denied
    );
    assert_eq!(
        check(&current, &mismatch, worker, true, epoch.clone()),
        denied
    );
    assert_eq!(check(&other, grant, worker, true, epoch.clone()), denied);
    assert_eq!(
        check(
            &current,
            grant,
            &authority("replacement"),
            true,
            epoch.clone()
        ),
        denied
    );
    assert_eq!(check(&current, grant, worker, false, epoch.clone()), denied);
    assert_eq!(check(&current, grant, worker, true, None), denied);
    assert_eq!(
        check(&current, grant, worker, true, epoch.clone()),
        Err("gateway_unavailable")
    );
    control.disconnect("hawk");
    assert_eq!(check(&current, grant, worker, true, epoch), denied);
}

#[tokio::test(start_paused = true)]
async fn bound_install_waits_for_the_replacement_channels_own_reply() {
    use crate::machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent};
    let control = crate::machine_control::MachineControl::default();
    let connect = || {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let token = control.install(
            "hawk".into(),
            "epoch".into(),
            false,
            MACHINE_PROTOCOL_VERSION,
            tx,
        );
        (token, rx)
    };
    let mut entry = entry();
    let wake = Arc::default();
    let (first, _old_commands) = connect();
    let (old, old_guard) = GatewayRetry::schedule(
        &mut entry.retry_after,
        &entry.grant,
        first.clone(),
        &control,
        &wake,
    )
    .unwrap();
    let (second, mut commands) = connect();
    let (new, guard) = GatewayRetry::schedule(
        &mut entry.retry_after,
        &entry.grant,
        second.clone(),
        &control,
        &wake,
    )
    .unwrap();
    assert!(
        !old.install(&control, "service-test", old_guard, || true)
            .await
    );
    assert!(
        commands.try_recv().is_err(),
        "old dispatch crossed connections"
    );
    let install = new.install(&control, "service-test", guard, || true);
    tokio::pin!(install);
    let command = tokio::select! {
        result = &mut install => panic!("premature install result {result}"),
        command = commands.recv() => command.unwrap(),
    };
    let MachineCommand::Execution {
        request_id,
        request,
    } = command
    else {
        panic!("expected install")
    };
    assert!(
        matches!(request.action, execution::Action::InstallCallGateway { grant } if grant == entry.grant)
    );
    let ack = || MachineEvent::ExecutionResponse {
        request_id: request_id.clone(),
        response: Box::new(execution::Response::CallGateway),
    };
    control.record_remote(&first, ack());
    tokio::select! {
        biased;
        result = &mut install => panic!("retired reply accepted {result}"),
        () = tokio::task::yield_now() => {}
    }
    control.record_remote(&second, ack());
    let acknowledged = install.await;
    assert!(acknowledged);
    let check = |entry: &GrantEntry| {
        check_grant(
            Some(entry),
            &second,
            &entry.grant,
            &entry.authority,
            true,
            entry.mcp_epoch.clone(),
        )
    };
    assert_eq!(check(&entry), Err("gateway_unavailable"));
    GatewayRetry::finish(
        &mut entry.retry_after,
        &new,
        &mut entry.installed_on,
        acknowledged,
    );
    assert_eq!(check(&entry), Ok(()));
}

#[tokio::test(start_paused = true)]
async fn reconnect_wake_waits_for_inventory_and_coalesces_before_the_periodic_tick() {
    use crate::server::machine_connection::wake_gateway_reconciliation;
    let runtime = crate::remote_runtime::RemoteRuntime::for_test(crate::core::Hub::new(), vec![]);
    let wake = Arc::new(tokio::sync::Notify::new());
    let connection = ConnectionToken::for_test("ovh", "new");
    let start = tokio::time::Instant::now();
    let wait = tokio::spawn(wake_gateway_reconciliation(
        connection.clone(),
        runtime.clone(),
        wake.clone(),
    ));
    tokio::task::yield_now().await;
    assert!(!wait.is_finished());
    runtime.connect_for_test();
    wait.await.unwrap();
    wake_gateway_reconciliation(connection, runtime, wake.clone()).await;
    wake.notified().await;
    assert!(start.elapsed() < RECONCILE_INTERVAL);
    assert!(
        tokio::time::timeout(Duration::ZERO, wake.notified())
            .await
            .is_err()
    );
}

fn connect_gateway(
    control: &crate::machine_control::MachineControl,
    machine: &str,
) -> (
    ConnectionToken,
    tokio::sync::mpsc::UnboundedReceiver<crate::machine_protocol::MachineCommand>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let token = control.install(
        machine.into(),
        "epoch".into(),
        false,
        crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        tx,
    );
    (token, rx)
}

#[cfg(feature = "machine-host")]
#[tokio::test(start_paused = true)]
async fn same_connection_replacement_waits_for_the_old_install_and_leaves_new_gateway_active() {
    use crate::machine_protocol::{MachineCommand, MachineEvent};
    use crate::managed_calls::host::CallHost;
    let control = crate::machine_control::MachineControl::default();
    let (connection, mut commands) = connect_gateway(&control, "hawk");
    let root = tempfile::tempdir().unwrap();
    let host = CallHost::new(root.path()).unwrap();
    let (events, _rx) = tokio::sync::mpsc::unbounded_channel();
    let _uplink = host.attach(events.clone());
    let wake = Arc::default();
    let schedule = |entry: &mut GrantEntry| {
        GatewayRetry::schedule(
            &mut entry.retry_after,
            &entry.grant,
            connection.clone(),
            &control,
            &wake,
        )
    };
    let apply = |command| {
        let MachineCommand::Execution {
            request_id,
            request,
        } = command
        else {
            panic!("expected execution")
        };
        let execution::Action::InstallCallGateway { grant } = request.action else {
            panic!("expected gateway install")
        };
        host.install_on(&grant, &events).unwrap();
        control.record_remote(
            &connection,
            MachineEvent::ExecutionResponse {
                request_id,
                response: Box::new(execution::Response::CallGateway),
            },
        );
    };
    let mut old = entry();
    old.grant.mcp = false;
    old.mcp_epoch = None;
    let (first, guard) = schedule(&mut old).unwrap();
    let installing = first.install(&control, "service-test", guard, || true);
    tokio::pin!(installing);
    let paused = tokio::select! {
        result = &mut installing => panic!("premature first result {result}"),
        command = commands.recv() => command.unwrap(),
    };
    drop(old);
    let mut replacement = entry();
    replacement.grant.grant_id = "replacement".into();
    assert!(schedule(&mut replacement).is_none());
    assert!(replacement.retry_after.is_none());
    assert!(commands.try_recv().is_err());
    apply(paused);
    assert!(installing.await);
    tokio::time::timeout(Duration::ZERO, wake.notified())
        .await
        .unwrap();
    let (second, guard) = schedule(&mut replacement).unwrap();
    let (accepted, ()) = tokio::join!(
        second.install(&control, "service-test", guard, || true),
        async { apply(commands.recv().await.unwrap()) }
    );
    assert!(accepted);
    GatewayRetry::finish(
        &mut replacement.retry_after,
        &second,
        &mut replacement.installed_on,
        accepted,
    );
    assert!(replacement.installed_on.unwrap().same(&connection));
    assert_eq!(
        host.installed_grant("parent"),
        Some(replacement.grant.grant_id)
    );
    assert!(commands.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn saturated_connection_does_not_block_other_machines_or_dispatch_revoked_work() {
    use crate::machine_protocol::{MachineCommand, MachineEvent};
    let control = crate::machine_control::MachineControl::default();
    let (stalled, mut stalled_commands) = connect_gateway(&control, "hawk");
    let (healthy, mut healthy_commands) = connect_gateway(&control, "other");
    let wake = Arc::default();
    let reservations: Vec<_> = (0..16)
        .map(|i| {
            control
                .reserve_gateway_install(&stalled, &format!("busy-{i}"), &wake)
                .unwrap()
        })
        .collect();
    let mut permits = Vec::new();
    for guard in &reservations {
        permits.push(guard.acquire().await);
    }
    let grant = entry().grant;
    let mut slot = None;
    let (queued, guard) =
        GatewayRetry::schedule(&mut slot, &grant, stalled, &control, &wake).unwrap();
    let registry = Mutex::new(slot);
    let waiting = queued.install(&control, "service-test", guard, || {
        registry
            .lock()
            .as_ref()
            .is_some_and(|retry| retry.pending(&queued))
    });
    tokio::pin!(waiting);
    tokio::select! {
        biased;
        result = &mut waiting => panic!("exceeded connection cap {result}"),
        () = tokio::task::yield_now() => {}
    }
    assert!(stalled_commands.try_recv().is_err());
    let (other, guard) =
        GatewayRetry::schedule(&mut None, &grant, healthy.clone(), &control, &wake).unwrap();
    let install = other.install(&control, "service-test", guard, || true);
    tokio::pin!(install);
    let command = tokio::select! {
        biased;
        result = &mut install => panic!("premature result {result}"),
        command = healthy_commands.recv() => command.unwrap(),
        () = tokio::time::sleep(Duration::from_millis(1)) => panic!("healthy connection blocked"),
    };
    let MachineCommand::Execution { request_id, .. } = command else {
        panic!("expected install")
    };
    control.record_remote(
        &healthy,
        MachineEvent::ExecutionResponse {
            request_id,
            response: Box::new(execution::Response::CallGateway),
        },
    );
    assert!(install.await);
    registry.lock().take();
    drop(permits.pop());
    assert!(!waiting.await);
    assert!(stalled_commands.try_recv().is_err());
}
