use super::super::tests::{binding, fixture, update};
use super::*;
use tokio::sync::mpsc;

fn connect(
    control: &MachineControl,
    machine: &str,
) -> (ConnectionToken, mpsc::UnboundedReceiver<MachineCommand>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (
        control.install(
            machine.into(),
            "same-epoch".into(),
            false,
            crate::machine_protocol::MCP_TRANSPORT_PROTOCOL_VERSION,
            tx,
        ),
        rx,
    )
}

#[tokio::test]
async fn relay_scope_rechecks_epoch_exact_grant_and_cancellation() {
    let (hub, meta, policies, store, _root) = fixture().await;
    let saved = policies
        .replace(&hub, &store, &meta, update(None, vec![binding()]))
        .await
        .unwrap();
    let control = Arc::new(MachineControl::default());
    let (runtime, _runtime_rx) = connect(&control, "runtime");
    let (execution, mut commands) = connect(&control, "execution");
    let grant = Grant {
        grant_id: "grant-one".into(),
        parent_session_id: meta.id.clone(),
        agent_api: true,
        agent_actions: true,
        mcp: true,
    };
    let session = Arc::new(Session {
        admission: Mutex::new(
            policies
                .admit(&hub, &meta.id, "runtime", &saved.epoch, "suger")
                .unwrap(),
        ),
        grant: grant.clone(),
        runtime,
        remote: Remote {
            control: Arc::clone(&control),
            connection: execution.clone(),
            handle: format!("mcp-{}", "a".repeat(32)),
            closed: AtomicBool::new(false),
        },
        cancelled: watch::channel(false).0,
        _permit: Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap(),
        view: false,
    });
    let request = RelayRequest {
        binding: "suger".into(),
        epoch: saved.epoch.clone(),
        action: RelayAction::Open,
    };
    assert!(session.owns(&execution, &grant, &request));
    let mut changed = grant.clone();
    changed.grant_id = "replacement".into();
    assert!(!session.owns(&execution, &changed, &request));
    // A view scope's process under the same grant, connection and epoch is
    // never addressable by the agent's relay requests, and its profile
    // carries only the view's tools.
    let view_admission = policies
        .admit(&hub, &meta.id, "runtime", &saved.epoch, "suger")
        .unwrap()
        .for_view(vec!["only_view".into()]);
    assert_eq!(view_admission.profile("svc").binding.tools, ["only_view"]);
    assert!(view_admission.is_view());
    let view = Session {
        admission: Mutex::new(view_admission),
        grant: grant.clone(),
        runtime: session.runtime.clone(),
        remote: Remote {
            control: Arc::clone(&control),
            connection: execution.clone(),
            handle: format!("mcp-{}", "b".repeat(32)),
            closed: AtomicBool::new(true),
        },
        cancelled: watch::channel(false).0,
        _permit: Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap(),
        view: true,
    };
    assert!(!view.owns(&execution, &grant, &request));
    session.scope_current(&policies, &hub, &control).unwrap();
    drop(InFlight {
        state: std::sync::Weak::new(),
        session: Arc::clone(&session),
        handle: "relay-test".into(),
        completed: true,
    });
    assert!(!*session.cancelled.borrow());
    assert!(commands.try_recv().is_err());
    let revoked = policies
        .replace(&hub, &store, &meta, update(Some(saved.epoch), vec![]))
        .await
        .unwrap();
    policies
        .replace(
            &hub,
            &store,
            &meta,
            update(Some(revoked.epoch), vec![binding()]),
        )
        .await
        .unwrap();
    assert!(session.scope_current(&policies, &hub, &control).is_err());
    let mut cancelled = session.cancelled.subscribe();
    let flight = InFlight {
        state: std::sync::Weak::new(),
        session: Arc::clone(&session),
        handle: "relay-test".into(),
        completed: false,
    };
    let mut pending = Box::pin(async {
        let _flight = flight;
        control
            .mcp_request_on_connection(
                &execution,
                TransportRequest::Request {
                    handle: session.remote.handle.clone(),
                    message: json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":"suger_read","arguments":{"code":"await new Promise(()=>{});"}}}),
                },
            )
            .await
    });
    assert!(futures::poll!(&mut pending).is_pending());
    assert!(matches!(
        commands.try_recv().unwrap(),
        MachineCommand::McpTransport {
            request: TransportRequest::Request { .. },
            ..
        }
    ));
    drop(pending);
    cancelled.changed().await.unwrap();
    assert!(*cancelled.borrow());
    assert!(
        session.subscribe_cancellation().is_err(),
        "a late subscriber must not wait for a second cancellation"
    );
    assert!(matches!(
        commands.try_recv().unwrap(),
        MachineCommand::McpTransport {
            request: TransportRequest::Close { .. },
            ..
        }
    ));
    session.end();
    assert!(commands.try_recv().is_err(), "close must be sent only once");
}

#[tokio::test]
async fn remote_close_never_moves_to_replacement_connection() {
    let control = Arc::new(MachineControl::default());
    let (old, _old_rx) = connect(&control, "execution");
    let remote = Remote {
        control: Arc::clone(&control),
        connection: old,
        handle: format!("mcp-{}", "a".repeat(32)),
        closed: AtomicBool::new(false),
    };
    let (_replacement, mut rx) = connect(&control, "execution");
    drop(remote);
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn replacing_either_connection_ends_the_scope() {
    for changed in ["runtime", "execution"] {
        let (hub, meta, policies, store, _root) = fixture().await;
        let saved = policies
            .replace(&hub, &store, &meta, update(None, vec![binding()]))
            .await
            .unwrap();
        let control = Arc::new(MachineControl::default());
        let (runtime, _runtime_rx) = connect(&control, "runtime");
        let (execution, _execution_rx) = connect(&control, "execution");
        let session = Session {
            admission: Mutex::new(
                policies
                    .admit(&hub, &meta.id, "runtime", &saved.epoch, "suger")
                    .unwrap(),
            ),
            grant: Grant {
                grant_id: "grant-one".into(),
                parent_session_id: meta.id.clone(),
                agent_api: true,
                agent_actions: true,
                mcp: true,
            },
            runtime,
            remote: Remote {
                control: Arc::clone(&control),
                connection: execution,
                handle: format!("mcp-{}", "a".repeat(32)),
                closed: AtomicBool::new(false),
            },
            cancelled: watch::channel(false).0,
            _permit: Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap(),
            view: false,
        };
        session.scope_current(&policies, &hub, &control).unwrap();
        let _replacement = connect(&control, changed);
        assert!(
            session.scope_current(&policies, &hub, &control).is_err(),
            "{changed}"
        );
    }
}

#[test]
fn relay_replies_satisfy_the_existing_gateway_envelope() {
    let success = envelope(json!({"handle":"relay-test"}));
    assert_eq!(success["schema"], 1);
    assert_eq!(success["state"], "ok");
    assert_eq!(success["result"]["handle"], "relay-test");
    let error = envelope(failure("mcp_not_admitted"));
    assert_eq!(error["schema"], 1);
    assert_eq!(error["state"], "error");
    assert_eq!(error["error"]["code"], "mcp_not_admitted");
}

#[tokio::test]
async fn renewal_ack_cannot_restore_expired_or_replaced_admission() {
    for cause in ["success", "expiry", "revoke"] {
        let (hub, meta, policies, store, _root) = fixture().await;
        let saved = policies
            .replace(&hub, &store, &meta, update(None, vec![binding()]))
            .await
            .unwrap();
        let mut admission = policies
            .admit(&hub, &meta.id, "runtime", &saved.epoch, "suger")
            .unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(20)).await;
        let candidate = admission.renewal(&policies, &hub).unwrap();
        match cause {
            "expiry" => {
                tokio::time::advance(Duration::from_secs(11)).await;
                assert!(candidate.current(&policies, &hub).is_ok());
                assert!(
                    admission
                        .commit_renewal(candidate, &policies, &hub)
                        .is_err()
                );
                assert!(admission.renewal(&policies, &hub).is_err());
            }
            "revoke" => {
                tokio::time::resume();
                let revoked = policies
                    .replace(&hub, &store, &meta, update(Some(saved.epoch), vec![]))
                    .await
                    .unwrap();
                policies
                    .replace(
                        &hub,
                        &store,
                        &meta,
                        update(Some(revoked.epoch), vec![binding()]),
                    )
                    .await
                    .unwrap();
                assert!(
                    admission
                        .commit_renewal(candidate, &policies, &hub)
                        .is_err()
                );
                continue;
            }
            _ => {
                admission
                    .commit_renewal(candidate, &policies, &hub)
                    .unwrap();
                tokio::time::advance(Duration::from_secs(11)).await;
                admission.current(&policies, &hub).unwrap();
            }
        }
        tokio::time::resume();
    }
}

/// One session of `relay` under handle `relay-test`, with the Machine's end.
struct Served {
    relay: Relay,
    session: Arc<Session>,
    execution: ConnectionToken,
    control: Arc<MachineControl>,
    commands: mpsc::UnboundedReceiver<MachineCommand>,
    policies: super::super::Policies,
    hub: super::super::Hub,
    _runtime: mpsc::UnboundedReceiver<MachineCommand>,
    _root: tempfile::TempDir,
}

impl Served {
    async fn new() -> Self {
        let (hub, meta, policies, store, root) = fixture().await;
        let saved = policies
            .replace(&hub, &store, &meta, update(None, vec![binding()]))
            .await
            .unwrap();
        let control = Arc::new(MachineControl::default());
        let (runtime, _runtime) = connect(&control, "runtime");
        let (execution, commands) = connect(&control, "execution");
        let session = Arc::new(Session {
            admission: Mutex::new(
                policies
                    .admit(&hub, &meta.id, "runtime", &saved.epoch, "suger")
                    .unwrap(),
            ),
            grant: Grant {
                grant_id: "grant-one".into(),
                parent_session_id: meta.id.clone(),
                agent_api: true,
                agent_actions: true,
                mcp: true,
            },
            runtime,
            remote: Remote {
                control: Arc::clone(&control),
                connection: execution.clone(),
                handle: format!("mcp-{}", "a".repeat(32)),
                closed: AtomicBool::new(false),
            },
            cancelled: watch::channel(false).0,
            _permit: Arc::new(Semaphore::new(1)).try_acquire_owned().unwrap(),
            view: false,
        });
        let relay = Relay::default();
        relay
            .sessions
            .lock()
            .insert("relay-test".into(), Arc::clone(&session));
        Self {
            relay,
            session,
            execution,
            control,
            commands,
            policies,
            hub,
            _runtime,
            _root: root,
        }
    }

    /// The next command's request and its ID.
    fn next(&mut self) -> (String, TransportRequest) {
        match self.commands.try_recv().unwrap() {
            MachineCommand::McpTransport {
                request_id,
                request,
            } => (request_id, request),
            other => panic!("unexpected command {other:?}"),
        }
    }

    fn answer(&self, request_id: String, response: Value) {
        self.control.record_remote(
            &self.execution,
            crate::machine_protocol::MachineEvent::McpTransportResponse {
                request_id,
                response,
            },
        );
    }
}

fn tool_call() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"suger_read","arguments":{}}})
}

#[tokio::test]
async fn an_idle_stop_seen_by_renewal_leaves_the_answer_to_the_message_in_flight() {
    // The Machine's answer to the message decides: it was never written, or
    // nobody knows. Neither is reported as the end of the authority.
    for code in ["mcp_handle_unavailable", "mcp_unavailable"] {
        let mut served = Served::new().await;
        let session = Arc::clone(&served.session);
        let mut message = Box::pin(session.deliver(tool_call()));
        assert!(futures::poll!(&mut message).is_pending());
        let (sent, request) = served.next();
        assert!(matches!(request, TransportRequest::Request { .. }));
        let profile = session
            .admission
            .lock()
            .profile(&format!("svc-{}", "a".repeat(32)));
        let mut renewal = Box::pin(renewal::extend(&session, profile));
        assert!(futures::poll!(&mut renewal).is_pending());
        let (renew, request) = served.next();
        assert!(matches!(request, TransportRequest::Renew { .. }));
        served.answer(renew, json!({"error":"mcp_unavailable"}));
        let lapse = renewal.await.unwrap_err();
        assert_eq!(lapse, renewal::Lapse::Process);
        renewal::end(&served.relay, "relay-test", &session, &lapse);
        // No later message takes the handle, and this one is not cancelled.
        assert!(served.relay.sessions.lock().is_empty());
        assert!(futures::poll!(&mut message).is_pending());
        assert!(served.commands.try_recv().is_err());
        served.answer(sent, json!({"error":code}));
        assert_eq!(message.await, Ok(Ok(json!({"error":code}))));
        session
            .scope_current(&served.policies, &served.hub, &served.control)
            .unwrap();
        // The process is closed once nothing holds the session.
        drop(session);
        let Served {
            session,
            mut commands,
            ..
        } = served;
        drop(session);
        assert!(matches!(
            commands.try_recv().unwrap(),
            MachineCommand::McpTransport {
                request: TransportRequest::Close { .. },
                ..
            }
        ));
    }
}

#[tokio::test]
async fn the_end_of_the_authority_still_interrupts_a_message_in_flight() {
    let mut served = Served::new().await;
    let session = Arc::clone(&served.session);
    let mut message = Box::pin(session.deliver(tool_call()));
    assert!(futures::poll!(&mut message).is_pending());
    let (sent, _) = served.next();
    renewal::end(
        &served.relay,
        "relay-test",
        &session,
        &renewal::Lapse::from("epoch_changed"),
    );
    served.answer(sent, json!({"error":"mcp_handle_unavailable"}));
    assert_eq!(message.await, Err("mcp_authority_ended"));
    assert!(served.relay.sessions.lock().is_empty());
    assert_eq!(
        session.deliver(tool_call()).await,
        Err("mcp_authority_ended")
    );
    let profile = session
        .admission
        .lock()
        .profile(&format!("svc-{}", "a".repeat(32)));
    assert_eq!(
        renewal::extend(&session, profile).await,
        Err(renewal::Lapse::Authority)
    );
}
