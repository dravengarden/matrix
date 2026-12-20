use super::*;
use crate::dialer::{Authenticated, Target};
use crate::passthrough_policy::{HomeValidatedGrant, NodeRole, PeerRpcRule};
use NodeRole::*;
use PeerRpcKind::*;
use tokio::time::{Duration, Instant, advance};

#[derive(Clone, Default)]
struct Network(Arc<Mutex<Links>>);

#[derive(Default)]
struct Links {
    lan: bool,
    tailnet: bool,
    edge: bool,
    stalled: bool,
    silent_direct: bool,
    bidirectional: Option<PeerConnectionHandle>,
    wrong_identity: bool,
    attempts: Vec<PeerLeg>,
}

impl Links {
    fn reachable(&self, leg: PeerLeg) -> bool {
        match leg {
            PeerLeg::Lan => self.lan,
            PeerLeg::Tailnet => self.tailnet,
            PeerLeg::Edge => self.edge,
        }
    }
}

struct Connector(Network, u64);

#[derive(Clone, Debug)]
struct Session(PeerConnectionHandle, PeerLeg);

impl ConnectionCloseHook for Session {
    fn close_handle(&self) -> &PeerConnectionHandle {
        &self.0
    }
}

impl DialConnector for Connector {
    type Connection = Session;

    async fn connect(
        &self,
        node: &NodeId,
        target: Target<'_>,
    ) -> anyhow::Result<Authenticated<Session>> {
        let leg = match target {
            Target::Lan(_) => PeerLeg::Lan,
            Target::Tailnet(_) => PeerLeg::Tailnet,
            Target::CloudflareEdge(_) => PeerLeg::Edge,
        };
        let silent = {
            let mut links = self.0.0.lock();
            links.attempts.push(leg);
            links.silent_direct && leg != PeerLeg::Edge
        };
        if silent {
            std::future::pending::<()>().await;
        }
        let mut links = self.0.0.lock();
        anyhow::ensure!(links.reachable(leg), "offline");
        let peer = if links.wrong_identity {
            id("other")
        } else {
            node.clone()
        };
        Ok(Authenticated {
            peer: peer.clone(),
            connection: Session(
                links
                    .bidirectional
                    .take()
                    .unwrap_or_else(|| PeerConnectionHandle::new(peer, self.1)),
                leg,
            ),
        })
    }

    async fn probe(&self, connection: &Session) -> anyhow::Result<()> {
        if self.0.0.lock().stalled {
            std::future::pending::<()>().await;
        }
        anyhow::ensure!(self.0.0.lock().reachable(connection.1), "link lost");
        Ok(())
    }
}

fn id(name: &str) -> NodeId {
    NodeId(name.into())
}

fn policy(name: &str, role: NodeRole) -> HostPlacementPolicy {
    HostPlacementPolicy {
        host_id: name.into(),
        role,
        deny_vendors: Default::default(),
        pin_runtime_host: None,
        allow_fallback_hosts: Default::default(),
        allow_duplicate_login: false,
        // Deliberately over-permissive to exercise the role ceiling.
        allowed_peer_rpcs: [RuntimeOnly, Home, Client]
            .into_iter()
            .map(|from| PeerRpcRule {
                from,
                to: role,
                kinds: [
                    BrainStream,
                    BrainResult,
                    BrainBlob,
                    HostedSessionMcpForward,
                    HomeAdmin,
                    Exec,
                    Deploy,
                ]
                .into(),
            })
            .collect(),
    }
}

type Router = PeerTransportRouter<Connector>;

fn install(
    router: &Router,
    network: &Network,
    name: &str,
    role: NodeRole,
    generation: u64,
) -> Result<(), PeerRouterError> {
    router.install_peer(
        id(name),
        generation,
        policy(name, role),
        NodeEndpoints {
            lan_ips: vec![[192, 168, 1, 2].into()],
            tailnet_ip: Some([100, 64, 1, 2].into()),
            edge_hostname: (name == "hawk").then(|| "hawk-edge.stormbird.xyz".into()),
        },
        Connector(network.clone(), generation),
    )
}

fn fixture(local: &str, role: NodeRole) -> (Router, Network) {
    let router = Router::new(policy(local, role), NetworkContext::default()).unwrap();
    let network = Network::default();
    network.0.lock().tailnet = true;
    install(&router, &network, "hawk", Home, 2).unwrap();
    (router, network)
}

fn rpc(target: &NodeId, kind: PeerRpcKind) -> PeerRpcEnvelope<'_> {
    PeerRpcEnvelope {
        target_node_id: target,
        kind,
        forward: None,
    }
}

#[tokio::test(start_paused = true)]
async fn r1_r5_tailnet_loss_falls_back_then_requires_stable_recovery() {
    let (router, network) = fixture("runtime", RuntimeOnly);
    let hawk = id("hawk");
    let request = rpc(&hawk, BrainStream);
    let (receipt, direct) = router.route(request).await.unwrap();
    assert_eq!(receipt.direction, PeerRpcDirection::Outbound);
    assert_eq!(direct.1, PeerLeg::Tailnet);
    network.0.lock().tailnet = false;
    network.0.lock().edge = true;
    let start = Instant::now();
    let (_, edge) = router.route(request).await.unwrap();
    assert!(start.elapsed() < Duration::from_secs(30));
    assert!(direct.0.is_closed());
    assert_eq!(edge.1, PeerLeg::Edge);
    let snapshot = router.diagnostics();
    assert_eq!(snapshot, router.diagnostics());
    assert_eq!(snapshot[0].active_leg, Some(PeerLeg::Edge));
    assert_eq!(
        snapshot[0].fallback_reason,
        Some(FallbackReason::LivenessFailed)
    );
    assert_eq!(snapshot[0].active_connections, 1);
    network.0.lock().tailnet = true;
    router.heartbeat(&hawk).await.unwrap();
    advance(Duration::from_secs(61)).await;
    network.0.lock().tailnet = false;
    router.heartbeat(&hawk).await.unwrap();
    network.0.lock().tailnet = true;
    for _ in 0..3 {
        router.heartbeat(&hawk).await.unwrap();
    }
    assert_eq!(
        router.route(request).await.unwrap().0.connection_id,
        edge.0.id()
    );
    advance(Duration::from_secs(60)).await;
    router.heartbeat(&hawk).await.unwrap();
    assert_eq!(router.route(request).await.unwrap().1.1, PeerLeg::Tailnet);
    assert_eq!(router.diagnostics()[0].fallback_reason, None);
    // The planned reconnect must not kill work on the draining Edge.
    assert!(!edge.0.is_closed());
    assert_eq!(router.diagnostics()[0].active_connections, 2);
    drop(edge);
    assert_eq!(router.diagnostics()[0].active_connections, 1);
}

#[tokio::test(start_paused = true)]
async fn r2_r6_shared_lan_survives_total_wan_loss() {
    for (name, role) in [("falcon", Home), ("mac", Client)] {
        let (router, network) = fixture(name, role);
        let hawk = id("hawk");
        let request = rpc(&hawk, BrainBlob);
        router.route(request).await.unwrap();
        *network.0.lock() = Links {
            lan: true,
            ..Default::default()
        };
        let (_, session) = router.route(request).await.unwrap();
        assert_eq!(session.1, PeerLeg::Lan);
        assert_eq!(network.0.lock().attempts, [PeerLeg::Lan]);
        assert_eq!(router.diagnostics()[0].active_leg, Some(PeerLeg::Lan));
        assert_eq!(router.diagnostics()[0].fallback_reason, None);
    }
}

#[tokio::test(start_paused = true)]
async fn cellular_skips_lan_even_after_interface_change() {
    let (router, network) = fixture("mac", Client);
    let hawk = id("hawk");
    let request = rpc(&hawk, BrainResult);
    network.0.lock().lan = true;
    router.route(request).await.unwrap();
    router.set_network(NetworkContext { on_cellular: true });
    network.0.lock().tailnet = false;
    network.0.lock().edge = true;
    let (_, session) = router.route(request).await.unwrap();
    assert_eq!(session.1, PeerLeg::Edge);
    assert_eq!(
        network.0.lock().attempts,
        [PeerLeg::Lan, PeerLeg::Tailnet, PeerLeg::Edge]
    );
    assert_eq!(
        router.diagnostics()[0].fallback_reason,
        Some(FallbackReason::TailnetFailed)
    );
}

#[tokio::test(start_paused = true)]
async fn revoke_all_sessions_fence_replays_and_leave_other_peers_live() {
    let (router, network) = fixture("falcon", Home);
    install(&router, &network, "mac", Client, 1).unwrap();
    let hawk = id("hawk");
    let falcon = id("falcon");
    let request = rpc(&hawk, BrainResult);
    let inbound = rpc(&falcon, BrainStream);
    let (_, session) = router.route(request).await.unwrap();
    let first = PeerConnectionHandle::new(hawk.clone(), 2);
    let second = PeerConnectionHandle::new(hawk.clone(), 2);
    for conn in [&first, &first, &second] {
        router.admit_inbound(conn, inbound).unwrap();
    }
    let other = PeerConnectionHandle::inbound(id("mac"), 1, PeerLeg::Lan);
    router.admit_inbound(&other, inbound).unwrap();
    assert_eq!(router.diagnostics()[0].active_connections, 3);
    let before = network.0.lock().attempts.clone();
    assert_eq!(
        router.apply_revocations(&[(hawk.clone(), 2)]),
        [session.0.id(), first.id(), second.id()]
    );
    for conn in [&first, &second, &session.0] {
        assert!(conn.is_closed());
        conn.cancelled().await;
        assert_eq!(
            router.admit_inbound(conn, inbound),
            Err(PeerRouterError::PeerRevoked)
        );
    }
    assert_eq!(
        router.route(request).await.unwrap_err(),
        PeerRouterError::PeerRevoked
    );
    assert_eq!(network.0.lock().attempts, before);
    assert!(!other.is_closed());
    router.admit_inbound(&other, inbound).unwrap();
    let diag = router.diagnostics();
    assert_eq!(diag[0].revoked_generation, Some(2));
    assert_eq!(diag[0].active_connections, 0);
    assert_eq!(diag[0].active_leg, None);
    assert_eq!(diag[0].fallback_reason, None);
    assert_eq!(diag[1].active_connections, 1);
    assert_eq!(diag[1].active_leg, Some(PeerLeg::Lan));
    other.close();
    assert_eq!(router.diagnostics()[1].active_leg, None);
    assert_eq!(router.diagnostics()[1].active_connections, 0);
    assert_eq!(
        install(&router, &network, "hawk", Home, 2),
        Err(PeerRouterError::PeerRevoked)
    );
    install(&router, &network, "hawk", Home, 3).unwrap();
    let (_, new) = router.route(request).await.unwrap();
    assert_ne!(new.0.id(), session.0.id());
    assert!(
        router
            .apply_revocations(&[(hawk.clone(), 1), (hawk, 2)])
            .is_empty()
    );
    assert!(!new.0.is_closed());
    assert_eq!(
        router.admit_inbound(&first, inbound),
        Err(PeerRouterError::PeerRevoked)
    );
    assert_eq!(router.diagnostics()[0].revoked_generation, Some(2));
}

#[tokio::test(start_paused = true)]
async fn revocation_interrupts_silent_probe_and_queued_rpc_without_waiting() {
    let (router, network) = fixture("falcon", Home);
    let hawk = id("hawk");
    let request = rpc(&hawk, BrainStream);
    let (_, connection) = router.route(request).await.unwrap();
    network.0.lock().stalled = true;
    let start = Instant::now();
    let mut probe = std::pin::pin!(router.heartbeat(&hawk));
    let mut queued = std::pin::pin!(router.route(request));
    assert!(futures::poll!(&mut probe).is_pending());
    assert!(futures::poll!(&mut queued).is_pending());
    assert_eq!(
        router.apply_revocations(&[(hawk.clone(), 2)]),
        [connection.0.id()]
    );
    assert_eq!(probe.await, Err(PeerRouterError::PeerRevoked));
    assert_eq!(queued.await.unwrap_err(), PeerRouterError::PeerRevoked);
    assert_eq!(start.elapsed(), Duration::ZERO);
    assert_eq!(router.diagnostics()[0].active_leg, None);
}

#[tokio::test(start_paused = true)]
async fn runtime_isolation_is_directional_and_precedes_every_dial() {
    let (runtime, network) = fixture("runtime", RuntimeOnly);
    let home = Router::new(policy("hawk", Home), NetworkContext::default()).unwrap();
    install(&home, &network, "runtime", RuntimeOnly, 1).unwrap();
    let hawk = id("hawk");
    let source = id("runtime");
    let incoming = PeerConnectionHandle::new(source.clone(), 1);
    let reversed = PeerConnectionHandle::new(hawk.clone(), 2);
    let denied = PeerRouterError::Denied(PlacementDenial::RpcNotAllowed);
    for kind in [HomeAdmin, Exec, Deploy] {
        let request = rpc(&hawk, kind);
        assert_eq!(runtime.route(request).await.unwrap_err(), denied);
        assert_eq!(home.admit_inbound(&incoming, request), Err(denied));
    }
    for kind in [BrainBlob, HomeAdmin, Exec, Deploy] {
        let request = rpc(&source, kind);
        assert_eq!(home.route(request).await.unwrap_err(), denied);
        assert_eq!(runtime.admit_inbound(&reversed, request), Err(denied));
    }
    let forward = McpForward {
        session_id: "session-a",
        scope: "read",
        grant: Some(HomeValidatedGrant {
            caller_id: "runtime",
            session_id: "session-a",
            scope: "read",
        }),
    };
    for invalid in [
        None,
        Some(McpForward {
            session_id: "session-b",
            ..forward
        }),
        Some(McpForward {
            scope: "write",
            ..forward
        }),
    ] {
        let request = PeerRpcEnvelope {
            forward: invalid,
            ..rpc(&hawk, HostedSessionMcpForward)
        };
        let error = PeerRouterError::Denied(PlacementDenial::MissingOrMismatchedGrant);
        assert_eq!(runtime.route(request).await.unwrap_err(), error);
        assert_eq!(home.admit_inbound(&incoming, request), Err(error));
    }
    assert!(network.0.lock().attempts.is_empty());
    assert_eq!(home.diagnostics()[0].active_connections, 1);
    for kind in [BrainBlob, BrainResult, BrainStream, HostedSessionMcpForward] {
        let request = PeerRpcEnvelope {
            forward: (kind == HostedSessionMcpForward).then_some(forward),
            ..rpc(&hawk, kind)
        };
        runtime.route(request).await.unwrap();
        assert_eq!(
            home.admit_inbound(&incoming, request).unwrap().direction,
            PeerRpcDirection::Inbound
        );
    }
    assert_eq!(home.diagnostics()[0].active_connections, 1);
    assert_eq!(runtime.route(rpc(&hawk, Exec)).await.unwrap_err(), denied);
    assert_eq!(home.admit_inbound(&incoming, rpc(&hawk, Exec)), Err(denied));
}

#[tokio::test(start_paused = true)]
async fn reject_mismatched_binding_generation_destination_and_dialed_identity() {
    let (router, network) = fixture("falcon", Home);
    let hawk = id("hawk");
    let falcon = id("falcon");
    for bad in [
        "",
        " other",
        "192.168.1.1",
        "falcon",
        "https://host",
        "matrix.local-loopback",
    ] {
        assert_eq!(
            install(&router, &network, bad, Home, 1),
            Err(PeerRouterError::InvalidIdentity)
        );
    }
    assert_eq!(
        router.install_peer(
            id("mac"),
            1,
            policy("hawk", Home),
            NodeEndpoints::default(),
            Connector(network.clone(), 1)
        ),
        Err(PeerRouterError::InvalidIdentity)
    );
    let wrong = PeerConnectionHandle::new(hawk.clone(), 1);
    assert_eq!(
        router.admit_inbound(&wrong, rpc(&falcon, Exec)),
        Err(PeerRouterError::InvalidIdentity)
    );
    let incoming = PeerConnectionHandle::new(hawk.clone(), 2);
    assert_eq!(
        router.admit_inbound(&incoming, rpc(&hawk, Exec)),
        Err(PeerRouterError::InvalidIdentity)
    );
    assert_eq!(
        router.route(rpc(&id("unknown"), Exec)).await.unwrap_err(),
        PeerRouterError::UnknownPeer
    );
    assert!(network.0.lock().attempts.is_empty());
    network.0.lock().wrong_identity = true;
    assert_eq!(
        router.route(rpc(&hawk, Exec)).await.unwrap_err(),
        PeerRouterError::Unavailable
    );
    network.0.lock().wrong_identity = false;
    router
        .install_peer(
            hawk.clone(),
            3,
            policy("hawk", Home),
            NodeEndpoints {
                tailnet_ip: Some([100, 64, 1, 2].into()),
                ..Default::default()
            },
            Connector(network, 2),
        )
        .unwrap();
    assert_eq!(
        router.route(rpc(&hawk, Exec)).await.unwrap_err(),
        PeerRouterError::InvalidIdentity
    );
    assert_eq!(router.diagnostics()[0].active_connections, 0);
}

#[tokio::test(start_paused = true)]
async fn revocation_covers_cache_only_sessions_and_pending_first_dial() {
    let (router, network) = fixture("falcon", Home);
    let hawk = id("hawk");
    let request = rpc(&hawk, BrainStream);
    let receipt = router.route(request).await.unwrap().0;
    assert_eq!(
        router.apply_revocations(&[(hawk.clone(), 2)]),
        [receipt.connection_id]
    );
    install(&router, &network, "hawk", Home, 3).unwrap();
    let mut first = std::pin::pin!(router.route(request));
    assert!(futures::poll!(&mut first).is_pending());
    assert!(router.apply_revocations(&[(hawk.clone(), 3)]).is_empty());
    assert_eq!(first.await.unwrap_err(), PeerRouterError::PeerRevoked);
    assert_eq!(router.diagnostics()[0].active_connections, 0);
    assert_eq!(router.diagnostics()[0].active_leg, None);
}

#[tokio::test(start_paused = true)]
async fn newer_generation_survives_a_late_floor_advance() {
    let (router, network) = fixture("falcon", Home);
    let hawk = id("hawk");
    install(&router, &network, "hawk", Home, 3).unwrap();
    let request = rpc(&hawk, BrainResult);
    let (receipt, session) = router.route(request).await.unwrap();
    assert_eq!(router.diagnostics()[0].revoked_generation, None);
    assert!(router.apply_revocations(&[(hawk.clone(), 2)]).is_empty());
    assert!(!session.0.is_closed());
    assert_eq!(router.route(request).await.unwrap().0, receipt);
    let diag = router.diagnostics();
    assert_eq!(diag[0].generation, Some(3));
    assert_eq!(diag[0].revoked_generation, Some(2));
    assert_eq!(diag[0].active_connections, 1);
    let stale = PeerConnectionHandle::new(hawk, 2);
    assert_eq!(
        router.register_inbound(&stale),
        Err(PeerRouterError::PeerRevoked)
    );
    assert!(stale.is_closed());
}

#[tokio::test(start_paused = true)]
async fn revoke_idle_and_denied_inbound_sessions_before_any_allowed_rpc() {
    let (router, network) = fixture("falcon", Home);
    install(&router, &network, "runtime", RuntimeOnly, 1).unwrap();
    let runtime = id("runtime");
    let idle = PeerConnectionHandle::inbound(runtime.clone(), 1, PeerLeg::Edge);
    let denied = PeerConnectionHandle::inbound(runtime.clone(), 1, PeerLeg::Tailnet);
    router.register_inbound(&idle).unwrap();
    assert_eq!(
        router.admit_inbound(&denied, rpc(&id("falcon"), Exec)),
        Err(PeerRouterError::Denied(PlacementDenial::RpcNotAllowed))
    );
    assert!(!idle.is_closed() && !denied.is_closed());
    assert_eq!(
        router.apply_revocations(&[(runtime, 1)]),
        [idle.id(), denied.id()]
    );
    assert!(idle.is_closed() && denied.is_closed());
    assert!(network.0.lock().attempts.is_empty());
}

#[tokio::test(start_paused = true)]
async fn inbound_registration_closes_invalid_bindings_and_rejects_closed_handles() {
    let (router, _) = fixture("falcon", Home);
    for (node, generation, error) in [
        ("other", 1, PeerRouterError::UnknownPeer),
        ("hawk", 1, PeerRouterError::InvalidIdentity),
    ] {
        let handle = PeerConnectionHandle::new(id(node), generation);
        assert_eq!(router.register_inbound(&handle), Err(error));
        assert!(handle.is_closed());
    }
    let closed = PeerConnectionHandle::new(id("hawk"), 2);
    closed.close();
    assert_eq!(
        router.register_inbound(&closed),
        Err(PeerRouterError::Unavailable)
    );
    assert_eq!(router.diagnostics()[0].active_connections, 0);
}

#[tokio::test(start_paused = true)]
async fn heartbeat_recovers_after_total_outage_and_same_generation_refresh() {
    let (router, network) = fixture("runtime", RuntimeOnly);
    let hawk = id("hawk");
    let unavailable = Err(PeerRouterError::Unavailable);
    assert!(router.route(rpc(&hawk, Exec)).await.is_err());
    assert_eq!(router.heartbeat(&hawk).await, unavailable);
    assert!(network.0.lock().attempts.is_empty());

    let (_, first) = router.route(rpc(&hawk, BrainStream)).await.unwrap();
    network.0.lock().tailnet = false;
    assert_eq!(router.heartbeat(&hawk).await, unavailable);
    assert!(first.0.is_closed());
    assert_eq!(router.diagnostics()[0].active_leg, None);
    network.0.lock().edge = true;
    router.heartbeat(&hawk).await.unwrap();
    assert_eq!(router.diagnostics()[0].active_leg, Some(PeerLeg::Edge));

    install(&router, &network, "hawk", Home, 2).unwrap();
    assert_eq!(router.diagnostics()[0].active_connections, 0);
    network.0.lock().tailnet = true;
    router.heartbeat(&hawk).await.unwrap();
    assert_eq!(router.diagnostics()[0].active_leg, Some(PeerLeg::Tailnet));
    router.apply_revocations(&[(hawk.clone(), 2)]);
    install(&router, &network, "hawk", Home, 3).unwrap();
    assert_eq!(router.heartbeat(&hawk).await, unavailable);
}

#[tokio::test(start_paused = true)]
async fn r1_silent_tailnet_times_out_and_redials_edge_within_retention() {
    let (router, network) = fixture("runtime", RuntimeOnly);
    let hawk = id("hawk");
    let request = rpc(&hawk, BrainStream);
    let (_, direct) = router.route(request).await.unwrap();
    assert_eq!(direct.1, PeerLeg::Tailnet);
    *network.0.lock() = Links {
        stalled: true,
        silent_direct: true,
        edge: true,
        ..Default::default()
    };
    let start = Instant::now();
    let mut redial = std::pin::pin!(router.route(request));
    assert!(futures::poll!(&mut redial).is_pending());
    advance(Duration::from_secs(9)).await;
    assert!(futures::poll!(&mut redial).is_pending());
    assert!(network.0.lock().attempts.is_empty());
    advance(Duration::from_secs(1)).await;
    assert!(futures::poll!(&mut redial).is_pending());
    assert_eq!(network.0.lock().attempts, [PeerLeg::Lan]);
    let (_, edge) = redial.await.unwrap();
    assert!(start.elapsed() < Duration::from_secs(13));
    assert!(direct.0.is_closed());
    assert_eq!(edge.1, PeerLeg::Edge);
    assert_eq!(
        router.diagnostics()[0].fallback_reason,
        Some(FallbackReason::LivenessTimeout)
    );
}

#[tokio::test(start_paused = true)]
async fn preferred_probes_never_block_verified_edge_or_bypass_admission() {
    let (router, network) = fixture("runtime", RuntimeOnly);
    let hawk = id("hawk");
    let request = rpc(&hawk, BrainStream);
    *network.0.lock() = Links {
        edge: true,
        ..Default::default()
    };
    let (receipt, edge) = router.route(request).await.unwrap();
    assert_eq!(edge.1, PeerLeg::Edge);
    network.0.lock().silent_direct = true;
    network.0.lock().attempts.clear();
    {
        let mut heartbeat = std::pin::pin!(router.heartbeat(&hawk));
        assert!(futures::poll!(&mut heartbeat).is_pending());
        advance(Duration::from_millis(200)).await;
        assert!(futures::poll!(&mut heartbeat).is_pending());
        assert_eq!(network.0.lock().attempts, [PeerLeg::Lan, PeerLeg::Tailnet]);
        let start = Instant::now();
        assert_eq!(
            router.route(rpc(&hawk, Exec)).await.unwrap_err(),
            PeerRouterError::Denied(PlacementDenial::RpcNotAllowed)
        );
        let (again, live) = futures::FutureExt::now_or_never(router.route(request))
            .expect("verified Edge must be immediately available")
            .unwrap();
        assert_eq!(again, receipt);
        assert_eq!(live.1, PeerLeg::Edge);
        assert_eq!(start.elapsed(), Duration::ZERO);
    }
    // Cancelling the probe must restore normal liveness checks.
    *network.0.lock() = Links {
        tailnet: true,
        ..Default::default()
    };
    let (_, direct) = router.route(request).await.unwrap();
    assert_eq!(direct.1, PeerLeg::Tailnet);
    assert!(edge.0.is_closed());
}

#[tokio::test(start_paused = true)]
async fn revoking_during_preferred_probe_stops_reuse_immediately() {
    let (router, network) = fixture("falcon", Home);
    let hawk = id("hawk");
    let request = rpc(&hawk, BrainResult);
    *network.0.lock() = Links {
        edge: true,
        ..Default::default()
    };
    let (_, session) = router.route(request).await.unwrap();
    let mut heartbeat = std::pin::pin!(router.heartbeat(&hawk));
    assert!(futures::poll!(&mut heartbeat).is_pending());
    assert_eq!(
        router.apply_revocations(&[(hawk.clone(), 2)]),
        [session.0.id()]
    );
    assert!(session.0.is_closed());
    assert_eq!(
        router.route(request).await.unwrap_err(),
        PeerRouterError::PeerRevoked
    );
    assert_eq!(heartbeat.await, Err(PeerRouterError::PeerRevoked));
}

#[tokio::test(start_paused = true)]
async fn inbound_first_bidirectional_socket_gains_dialed_leg_and_stays_live() {
    let (router, network) = fixture("falcon", Home);
    let hawk = id("hawk");
    let handle = PeerConnectionHandle::new(hawk.clone(), 2);
    let falcon = id("falcon");
    router
        .admit_inbound(&handle, rpc(&falcon, BrainBlob))
        .unwrap();
    assert_eq!(router.diagnostics()[0].active_leg, None);
    network.0.lock().bidirectional = Some(handle.clone());
    let request = rpc(&hawk, BrainStream);
    assert_eq!(
        router.route(request).await.unwrap().0.connection_id,
        handle.id()
    );
    router
        .admit_inbound(&handle, rpc(&falcon, BrainBlob))
        .unwrap();
    router.heartbeat(&hawk).await.unwrap();
    assert_eq!(
        router.route(request).await.unwrap().0.connection_id,
        handle.id()
    );
    assert!(!handle.is_closed());
    let diag = router.diagnostics();
    assert_eq!(diag[0].active_connections, 1);
    assert_eq!(diag[0].active_leg, Some(PeerLeg::Tailnet));
    assert_eq!(network.0.lock().attempts, [PeerLeg::Lan, PeerLeg::Tailnet]);
    assert_eq!(
        router.peers.lock()[&hawk].sessions.active[&handle.id()].leg,
        Some(PeerLeg::Tailnet)
    );
}
