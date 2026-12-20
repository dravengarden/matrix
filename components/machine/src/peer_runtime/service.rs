use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures::{StreamExt, stream::FuturesUnordered};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval};

use super::{PeerConfig, PeerRuntimeConfig, config::valid_host};
use crate::dialer::{DialConnector, NetworkContext, NodeEndpoints, NodeId};
use crate::passthrough_policy::HostPlacementPolicy;
use crate::peer_router::{
    ConnectionCloseHook, PeerConnectionHandle, PeerRouteReceipt, PeerRouterError, PeerRpcEnvelope,
    PeerTransportRouter,
};

pub struct PeerRuntimeService<C: DialConnector> {
    router: Arc<PeerTransportRouter<C>>,
    maintenance: Arc<Mutex<()>>,
    static_peers: Option<HashMap<NodeId, HostPlacementPolicy>>,
}

impl<C: DialConnector> PeerRuntimeService<C>
where
    C::Connection: ConnectionCloseHook,
{
    pub fn new(
        local: HostPlacementPolicy,
        network: NetworkContext,
    ) -> Result<Self, PeerRouterError> {
        Ok(Self {
            router: Arc::new(PeerTransportRouter::new(local, network)?),
            maintenance: Arc::default(),
            static_peers: None,
        })
    }

    /// The host must check each binding against current verified membership
    /// and signed hints before returning its authenticated connector.
    pub fn from_config(
        config: PeerRuntimeConfig,
        network: NetworkContext,
        mut verified_connector: impl FnMut(&PeerConfig) -> Result<C, PeerRouterError>,
    ) -> Result<Self, PeerRouterError> {
        let mut service = Self::new(config.local, network)?;
        let mut policies = HashMap::new();
        service.apply_revocations(&config.revocations);
        for peer in config.peers {
            let connector = verified_connector(&peer)?;
            let endpoints = peer.endpoints();
            let node = NodeId(peer.policy.host_id.clone());
            policies.insert(node.clone(), peer.policy.clone());
            service.install_peer(node, peer.generation, peer.policy, endpoints, connector)?;
        }
        service.static_peers = Some(policies);
        Ok(service)
    }

    /// Refresh a verified binding. A service loaded from disk requires a
    /// configuration reload for any change to the static peer policy.
    pub fn install_peer(
        &self,
        node: NodeId,
        generation: u64,
        policy: HostPlacementPolicy,
        endpoints: NodeEndpoints,
        connector: C,
    ) -> Result<(), PeerRouterError> {
        if let Some(policies) = &self.static_peers {
            let expected = policies.get(&node).ok_or(PeerRouterError::UnknownPeer)?;
            if expected != &policy {
                return Err(PeerRouterError::InvalidIdentity);
            }
        }
        self.router
            .install_peer(node, generation, policy, endpoints, connector)
    }

    pub async fn route(
        &self,
        rpc: PeerRpcEnvelope<'_>,
    ) -> Result<(PeerRouteReceipt, C::Connection), PeerRouterError> {
        self.router.route(rpc).await
    }

    pub fn register_inbound(&self, handle: &PeerConnectionHandle) -> Result<(), PeerRouterError> {
        self.router.register_inbound(handle)
    }

    pub fn admit_inbound(
        &self,
        handle: &PeerConnectionHandle,
        rpc: PeerRpcEnvelope<'_>,
    ) -> Result<PeerRouteReceipt, PeerRouterError> {
        self.router.admit_inbound(handle, rpc)
    }

    pub fn apply_revocations(&self, removals: &[(NodeId, u64)]) -> Vec<u64> {
        self.router.apply_revocations(removals)
    }

    pub fn set_network(&self, network: NetworkContext) {
        self.router.set_network(network);
    }

    pub fn diagnostics_json(&self) -> serde_json::Result<String> {
        let mut rows = self.router.diagnostics();
        // A removal can precede installation (and its node ID validation).
        rows.retain(|row| valid_host(&row.node_id.0));
        serde_json::to_string(&rows)
    }

    /// One in-flight future per peer. Dropping the set cancels all probes
    /// together, including any queued behind a foreground route.
    pub fn spawn_heartbeat_loop(
        &self,
        period: Duration,
        mut shutdown: watch::Receiver<bool>,
    ) -> anyhow::Result<JoinHandle<()>>
    where
        C: Send + 'static,
        C::Connection: 'static,
    {
        anyhow::ensure!(!period.is_zero(), "zero heartbeat period");
        let guard = self.maintenance.clone().try_lock_owned()?;
        let router = self.router.clone();
        let mut ticks = interval(period);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        Ok(tokio::spawn(async move {
            let _guard = guard;
            let mut busy = HashSet::new();
            let mut probes = FuturesUnordered::new();
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|stop| *stop) => break,
                    Some(node) = probes.next(), if !probes.is_empty() => {
                        busy.remove(&node);
                    }
                    _ = ticks.tick() => {
                        for row in router.diagnostics() {
                            if row.generation.is_some() && busy.insert(row.node_id.clone()) {
                                let router = &router;
                                probes.push(async move {
                                    // The dialer bounds each attempt and retries on the next tick.
                                    let _ = router.heartbeat(&row.node_id).await;
                                    row.node_id
                                });
                            }
                        }
                    }
                }
            }
        }))
    }
}
