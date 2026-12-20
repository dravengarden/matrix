//! Peer RPC admission and session selection (req-ca5301/3, req-ab5308).
//! Home supplies verified membership and persisted floors. Only the host sees
//! endpoints and runs maintenance. Routing never sends or repeats an effect.

mod connection;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};

use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::{Mutex as AsyncMutex, watch};

use crate::dialer::{
    DialConnector, FallbackReason, Leg, MatrixDialer, NetworkContext, NodeEndpoints, NodeId,
};
pub use crate::passthrough_policy::PeerRpcKind;
use crate::passthrough_policy::{
    HostPlacementPolicy, McpForward, PlacementDenial, PlacementRequest, evaluate_placement,
};
pub use connection::{ConnectionCloseHook, PeerConnectionHandle};

/// The forward grant, if any, must come from Home validation, never wire data.
#[derive(Clone, Copy)]
pub struct PeerRpcEnvelope<'a> {
    pub target_node_id: &'a NodeId,
    pub kind: PeerRpcKind,
    pub forward: Option<McpForward<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerRpcDirection {
    Outbound,
    Inbound,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PeerRouteReceipt {
    pub peer: NodeId,
    pub kind: PeerRpcKind,
    pub direction: PeerRpcDirection,
    pub connection_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerRouterError {
    InvalidIdentity,
    UnknownPeer,
    PeerRevoked,
    Denied(PlacementDenial),
    InvalidEndpoints,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerLeg {
    Lan,
    Tailnet,
    Edge,
}

impl From<Leg> for PeerLeg {
    fn from(leg: Leg) -> Self {
        match leg {
            Leg::Lan => Self::Lan,
            Leg::Tailnet => Self::Tailnet,
            Leg::CloudflareEdge => Self::Edge,
        }
    }
}

/// Scoped inspection only. No addresses or grants are included.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct PeerRouterDiagnostics {
    pub node_id: NodeId,
    pub generation: Option<u64>,
    pub revoked_generation: Option<u64>,
    pub active_leg: Option<PeerLeg>,
    pub fallback_reason: Option<FallbackReason>,
    pub active_connections: usize,
}

struct Peer<C: DialConnector> {
    policy: HostPlacementPolicy,
    generation: u64,
    dialer: AsyncMutex<MatrixDialer<C>>,
    evicted: watch::Sender<bool>,
}

struct Tracked {
    signal: Weak<watch::Sender<bool>>,
    leg: Option<PeerLeg>,
}

impl Tracked {
    fn live(&self) -> bool {
        self.signal.upgrade().is_some_and(|s| !*s.borrow())
    }

    fn close(self) -> bool {
        self.signal.upgrade().is_some_and(|s| !s.send_replace(true))
    }
}

#[derive(Default)]
struct Sessions {
    active: BTreeMap<u64, Tracked>,
    outbound: Option<u64>,
    fallback: Option<FallbackReason>,
}

impl Sessions {
    fn track(&mut self, handle: &PeerConnectionHandle, leg: Option<PeerLeg>) {
        if !self.active.contains_key(&handle.id) {
            self.active.retain(|_, session| session.live());
            self.active.insert(
                handle.id,
                Tracked {
                    signal: Arc::downgrade(&handle.closed),
                    leg,
                },
            );
        }
    }

    fn outbound_leg(&self) -> Option<PeerLeg> {
        self.active.get(&self.outbound?).filter(|s| s.live())?.leg
    }

    // Prefer the selected dialer path, then the newest live accepted socket.
    fn active_leg(&self) -> Option<PeerLeg> {
        self.outbound_leg().or_else(|| {
            self.active
                .values()
                .rev()
                .filter(|s| s.live())
                .find_map(|s| s.leg)
        })
    }
}

struct Slot<C: DialConnector> {
    floor: Option<u64>,
    peer: Option<Arc<Peer<C>>>,
    sessions: Sessions,
}

impl<C: DialConnector> Slot<C> {
    fn empty() -> Self {
        Self {
            floor: None,
            peer: None,
            sessions: Sessions::default(),
        }
    }

    fn admitted(&self, generation: Option<u64>) -> Result<&Arc<Peer<C>>, PeerRouterError> {
        if self
            .floor
            .is_some_and(|floor| generation.map_or(self.peer.is_none(), |g| g <= floor))
        {
            return Err(PeerRouterError::PeerRevoked);
        }
        let peer = self.peer.as_ref().ok_or(PeerRouterError::UnknownPeer)?;
        if generation.is_some_and(|g| g != peer.generation) {
            return Err(PeerRouterError::InvalidIdentity);
        }
        Ok(peer)
    }

    fn evict(&mut self, closed: &mut Vec<u64>) {
        if let Some(peer) = &self.peer {
            peer.evicted.send_replace(true);
        }
        for (id, session) in std::mem::take(&mut self.sessions).active {
            if session.close() {
                closed.push(id);
            }
        }
        // Keep the cached socket alive until its cancellation has been signalled.
        self.peer = None;
    }
}

pub struct PeerTransportRouter<C: DialConnector> {
    local: HostPlacementPolicy,
    network: Mutex<NetworkContext>,
    // Never held across I/O. Eviction must preempt even a silent probe.
    peers: Mutex<HashMap<NodeId, Slot<C>>>,
}

fn validate(id: &NodeId, policy: &HostPlacementPolicy) -> Result<(), PeerRouterError> {
    if id.0 != policy.host_id
        || id.0.is_empty()
        || id.0 == "matrix.local-loopback"
        || id.0.parse::<std::net::IpAddr>().is_ok()
        || id
            .0
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | ':' | '\\'))
    {
        return Err(PeerRouterError::InvalidIdentity);
    }
    Ok(())
}

fn allow(
    from: &HostPlacementPolicy,
    to: &HostPlacementPolicy,
    rpc: PeerRpcEnvelope<'_>,
) -> Result<(), PeerRouterError> {
    if rpc.target_node_id.0 != to.host_id {
        return Err(PeerRouterError::InvalidIdentity);
    }
    evaluate_placement(
        to,
        PlacementRequest::PeerRpc {
            peer_id: &from.host_id,
            peer_role: from.role,
            kind: rpc.kind,
            forward: rpc.forward,
        },
    )
    .map_err(PeerRouterError::Denied)
}

impl<C: DialConnector> PeerTransportRouter<C>
where
    C::Connection: ConnectionCloseHook,
{
    pub fn new(
        local: HostPlacementPolicy,
        network: NetworkContext,
    ) -> Result<Self, PeerRouterError> {
        validate(&NodeId(local.host_id.clone()), &local)?;
        Ok(Self {
            local,
            network: Mutex::new(network),
            peers: Mutex::default(),
        })
    }

    pub fn set_network(&self, network: NetworkContext) {
        *self.network.lock() = network;
    }

    /// Install a verified netmap binding. Replacement retires the previous
    /// dialer and its sessions, including queued work for the old binding.
    pub fn install_peer(
        &self,
        node: NodeId,
        generation: u64,
        policy: HostPlacementPolicy,
        endpoints: NodeEndpoints,
        connector: C,
    ) -> Result<(), PeerRouterError> {
        validate(&node, &policy)?;
        if self.local.host_id == node.0 || generation == 0 {
            return Err(PeerRouterError::InvalidIdentity);
        }
        let dialer = MatrixDialer::new(node.clone(), endpoints, connector).map_err(|error| {
            tracing::debug!(%error, "invalid peer endpoint binding");
            PeerRouterError::InvalidEndpoints
        })?;
        let mut peers = self.peers.lock();
        let slot = peers.entry(node).or_insert_with(Slot::empty);
        if slot.floor.is_some_and(|floor| generation <= floor) {
            return Err(PeerRouterError::PeerRevoked);
        }
        if slot
            .peer
            .as_ref()
            .is_some_and(|current| generation < current.generation)
        {
            return Err(PeerRouterError::InvalidIdentity);
        }
        slot.evict(&mut Vec::new());
        slot.peer = Some(Arc::new(Peer {
            generation,
            policy,
            dialer: AsyncMutex::new(dialer),
            evicted: watch::channel(false).0,
        }));
        Ok(())
    }

    /// Apply durable floor advances, including for nodes not yet installed.
    pub fn apply_revocations(&self, removals: &[(NodeId, u64)]) -> Vec<u64> {
        let mut peers = self.peers.lock();
        let mut closed = Vec::new();
        for (id, generation) in removals {
            let slot = peers.entry(id.clone()).or_insert_with(Slot::empty);
            if slot.floor.is_none_or(|old| *generation > old) {
                slot.floor = Some(*generation);
                slot.evict(&mut closed);
            }
        }
        closed.sort_unstable();
        closed
    }

    pub fn diagnostics(&self) -> Vec<PeerRouterDiagnostics> {
        let peers = self.peers.lock();
        let mut result: Vec<_> = peers
            .iter()
            .map(|(id, slot)| {
                let sessions = &slot.sessions;
                PeerRouterDiagnostics {
                    node_id: id.clone(),
                    generation: slot.peer.as_ref().map(|p| p.generation),
                    revoked_generation: slot.floor,
                    active_leg: sessions.active_leg(),
                    fallback_reason: sessions.fallback,
                    active_connections: sessions.active.values().filter(|s| s.live()).count(),
                }
            })
            .collect();
        result.sort_by(|a, b| a.node_id.0.cmp(&b.node_id.0));
        result
    }

    /// Check every request on the authenticated connection before dispatch.
    pub fn admit_inbound(
        &self,
        handle: &PeerConnectionHandle,
        rpc: PeerRpcEnvelope<'_>,
    ) -> Result<PeerRouteReceipt, PeerRouterError> {
        let mut peers = self.peers.lock();
        let slot = peers
            .get_mut(&handle.peer)
            .ok_or(PeerRouterError::UnknownPeer)?;
        let peer = slot.admitted(Some(handle.generation))?;
        allow(&peer.policy, &self.local, rpc)?;
        if handle.is_closed() {
            return Err(PeerRouterError::Unavailable);
        }
        slot.sessions.track(handle, handle.inbound_leg);
        Ok(PeerRouteReceipt {
            peer: handle.peer.clone(),
            kind: rpc.kind,
            direction: PeerRpcDirection::Inbound,
            connection_id: handle.id,
        })
    }

    /// Return the authenticated transport for this RPC. The caller owns
    /// dispatch and operation identity, including any uncertain outcomes.
    pub async fn route(
        &self,
        rpc: PeerRpcEnvelope<'_>,
    ) -> Result<(PeerRouteReceipt, C::Connection), PeerRouterError> {
        let connection = self.connect(rpc.target_node_id, Some(rpc)).await?;
        let receipt = PeerRouteReceipt {
            peer: rpc.target_node_id.clone(),
            kind: rpc.kind,
            direction: PeerRpcDirection::Outbound,
            connection_id: connection.close_handle().id,
        };
        Ok((receipt, connection))
    }

    /// Host heartbeat. Only maintain a previously admitted route. Preferred
    /// path probes never count ordinary RPC traffic toward the stability gate.
    pub async fn heartbeat(&self, node: &NodeId) -> Result<(), PeerRouterError> {
        self.connect(node, None).await.map(drop)
    }

    async fn connect(
        &self,
        node: &NodeId,
        rpc: Option<PeerRpcEnvelope<'_>>,
    ) -> Result<C::Connection, PeerRouterError> {
        let peer = {
            let peers = self.peers.lock();
            let slot = peers.get(node).ok_or(PeerRouterError::UnknownPeer)?;
            let peer = slot.admitted(None)?;
            if let Some(rpc) = rpc {
                allow(&self.local, &peer.policy, rpc)?;
            } else if slot.sessions.outbound.is_none() {
                return Err(PeerRouterError::Unavailable);
            }
            Arc::clone(peer)
        };

        let mut evicted = peer.evicted.subscribe();
        tokio::select! {
            biased;
            _ = evicted.wait_for(|gone| *gone) => Err(PeerRouterError::PeerRevoked),
            result = self.refresh(node, &peer, rpc.is_none()) => result,
        }
    }

    async fn refresh(
        &self,
        node: &NodeId,
        peer: &Peer<C>,
        maintenance: bool,
    ) -> Result<C::Connection, PeerRouterError> {
        let mut dialer = peer.dialer.lock().await;
        if *peer.evicted.borrow() {
            return Err(PeerRouterError::PeerRevoked);
        }
        let network = *self.network.lock();
        let disconnect = {
            let peers = self.peers.lock();
            let sessions = &peers[node].sessions;
            match sessions.outbound_leg() {
                None => sessions.outbound.is_some(),
                Some(leg) => network.on_cellular && leg == PeerLeg::Lan,
            }
        };
        if disconnect {
            dialer.disconnect();
        }
        let changed = dialer.check_liveness(network).await;
        let failback = maintenance
            && matches!(changed, Ok(false))
            && dialer.probe_preferred(network).await.is_some();
        if failback {
            // Existing RPCs retain their own handles until drained.
            dialer.disconnect();
        }
        let replaced = !matches!(changed, Ok(false));
        let result = match changed {
            Err(error) => Err(error),
            Ok(_) => dialer.dial(network).await.cloned(),
        }
        .map_err(|error| {
            tracing::debug!(%error, "peer connection unavailable");
            PeerRouterError::Unavailable
        });

        // Publish under the same lock that advances floors. A racing eviction
        // may have won after authentication or while waiting for the dialer.
        let mut peers = self.peers.lock();
        if *peer.evicted.borrow() {
            if let Ok(connection) = result {
                connection.close_handle().close();
            }
            return Err(PeerRouterError::PeerRevoked);
        }
        let slot = peers.get_mut(node).expect("slots retain floors");
        let sessions = &mut slot.sessions;
        if let Some(id) = sessions.outbound.take()
            && !failback
            && replaced
            && let Some(session) = sessions.active.remove(&id)
        {
            session.close();
        }
        let snapshot = dialer.snapshot();
        sessions.fallback = snapshot.fallback_reason;
        let connection = result?;
        let handle = connection.close_handle();
        if handle.peer != *node || handle.generation != peer.generation || handle.is_closed() {
            handle.close();
            dialer.disconnect();
            sessions.fallback = None;
            if handle.peer == *node && slot.floor.is_some_and(|floor| handle.generation <= floor) {
                return Err(PeerRouterError::PeerRevoked);
            }
            return Err(PeerRouterError::InvalidIdentity);
        }
        let leg = snapshot.active_leg.ok_or(PeerRouterError::Unavailable)?;
        sessions.outbound = Some(handle.id);
        sessions.track(handle, Some(leg.into()));
        Ok(connection)
    }
}
