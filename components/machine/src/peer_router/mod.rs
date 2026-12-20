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

struct Published<T> {
    id: u64,
    leg: PeerLeg,
    connection: T,
}

struct Sessions<T> {
    active: BTreeMap<u64, Tracked>,
    outbound: Option<Published<T>>,
    probing_preferred: bool,
    fallback: Option<FallbackReason>,
}

impl<T> Default for Sessions<T> {
    fn default() -> Self {
        Self {
            active: BTreeMap::new(),
            outbound: None,
            probing_preferred: false,
            fallback: None,
        }
    }
}

impl<T> Sessions<T> {
    fn track(&mut self, handle: &PeerConnectionHandle, leg: Option<PeerLeg>) {
        if let Some(session) = self.active.get_mut(&handle.id) {
            session.leg = leg.or(session.leg);
        } else {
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

    fn live_outbound(&self) -> Option<&Published<T>> {
        self.outbound
            .as_ref()
            .filter(|out| self.active.get(&out.id).is_some_and(Tracked::live))
    }

    // Prefer the selected dialer path, then the newest live accepted socket.
    fn active_leg(&self) -> Option<PeerLeg> {
        self.live_outbound().map(|out| out.leg).or_else(|| {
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
    maintain: bool,
    sessions: Sessions<C::Connection>,
}

impl<C: DialConnector> Slot<C> {
    fn empty() -> Self {
        Self {
            floor: None,
            peer: None,
            maintain: false,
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
        self.maintain = false;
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

// Look up this exact installation while holding the same lock as eviction.
// Even an endpoint refresh at the same generation replaces the binding.
fn bound_slot<'a, C: DialConnector>(
    peers: &'a mut HashMap<NodeId, Slot<C>>,
    node: &NodeId,
    peer: &Peer<C>,
) -> Result<&'a mut Slot<C>, PeerRouterError> {
    peers
        .get_mut(node)
        .filter(|slot| {
            slot.peer
                .as_deref()
                .is_some_and(|current| std::ptr::eq(current, peer))
        })
        .ok_or(PeerRouterError::PeerRevoked)
}

// Dropping a heartbeat future also ends the window for reusing verified Edge.
struct PreferredProbe<'a, C: DialConnector> {
    router: &'a PeerTransportRouter<C>,
    node: &'a NodeId,
    peer: &'a Peer<C>,
}

impl<'a, C: DialConnector> PreferredProbe<'a, C> {
    fn start(
        router: &'a PeerTransportRouter<C>,
        node: &'a NodeId,
        peer: &'a Peer<C>,
    ) -> Result<Self, PeerRouterError> {
        bound_slot(&mut router.peers.lock(), node, peer)?
            .sessions
            .probing_preferred = true;
        Ok(Self { router, node, peer })
    }
}

impl<C: DialConnector> Drop for PreferredProbe<'_, C> {
    fn drop(&mut self) {
        if let Ok(slot) = bound_slot(&mut self.router.peers.lock(), self.node, self.peer) {
            slot.sessions.probing_preferred = false;
        }
    }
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
        let maintain = slot.maintain
            && slot
                .peer
                .as_ref()
                .is_some_and(|p| p.generation == generation);
        slot.evict(&mut Vec::new());
        slot.maintain = maintain;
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
                if slot
                    .peer
                    .as_ref()
                    .is_some_and(|peer| peer.generation <= *generation)
                {
                    slot.evict(&mut closed);
                }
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

    /// Register immediately after authentication, before waiting for an RPC.
    pub fn register_inbound(&self, handle: &PeerConnectionHandle) -> Result<(), PeerRouterError> {
        Self::track_inbound(&mut self.peers.lock(), handle).map(drop)
    }

    fn track_inbound(
        peers: &mut HashMap<NodeId, Slot<C>>,
        handle: &PeerConnectionHandle,
    ) -> Result<Arc<Peer<C>>, PeerRouterError> {
        let slot = peers
            .get_mut(&handle.peer)
            .ok_or(PeerRouterError::UnknownPeer)
            .inspect_err(|_| handle.close())?;
        let peer = slot
            .admitted(Some(handle.generation))
            .cloned()
            .inspect_err(|_| handle.close())?;
        if handle.is_closed() {
            return Err(PeerRouterError::Unavailable);
        }
        slot.sessions.track(handle, handle.inbound_leg);
        Ok(peer)
    }

    /// Check every request on the authenticated connection before dispatch.
    pub fn admit_inbound(
        &self,
        handle: &PeerConnectionHandle,
        rpc: PeerRpcEnvelope<'_>,
    ) -> Result<PeerRouteReceipt, PeerRouterError> {
        let mut peers = self.peers.lock();
        let peer = Self::track_inbound(&mut peers, handle)?;
        allow(&peer.policy, &self.local, rpc)?;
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
            let mut peers = self.peers.lock();
            let slot = peers.get_mut(node).ok_or(PeerRouterError::UnknownPeer)?;
            let peer = Arc::clone(slot.admitted(None)?);
            if let Some(rpc) = rpc {
                allow(&self.local, &peer.policy, rpc)?;
                slot.maintain = true;
                if slot.sessions.probing_preferred
                    && let Some(out) = slot.sessions.live_outbound()
                    && out.leg == PeerLeg::Edge
                {
                    return Ok(out.connection.clone());
                }
            } else if !slot.maintain {
                return Err(PeerRouterError::Unavailable);
            }
            peer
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
        let network = *self.network.lock();
        {
            let mut peers = self.peers.lock();
            let sessions = &mut bound_slot(&mut peers, node, peer)?.sessions;
            if let Some(out) = &sessions.outbound
                && (sessions.live_outbound().is_none()
                    || (network.on_cellular && out.leg == PeerLeg::Lan))
            {
                if let Some(session) = sessions.active.remove(&out.id) {
                    session.close();
                }
                sessions.outbound = None;
                dialer.disconnect();
            }
        }
        let changed = dialer.check_liveness(network).await;
        if maintenance
            && matches!(changed, Ok(false))
            && dialer.snapshot().active_leg == Some(Leg::CloudflareEdge)
        {
            let _probe = PreferredProbe::start(self, node, peer)?;
            if dialer.probe_preferred(network).await.is_some() {
                // Existing RPCs retain their own handles until drained.
                bound_slot(&mut self.peers.lock(), node, peer)?
                    .sessions
                    .outbound = None;
                dialer.disconnect();
            }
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
        let slot = bound_slot(&mut peers, node, peer).inspect_err(|_| {
            if let Ok(connection) = &result {
                connection.close_handle().close();
            }
        })?;
        let sessions = &mut slot.sessions;
        if let Some(out) = sessions.outbound.take()
            && replaced
            && let Some(session) = sessions.active.remove(&out.id)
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
        let leg = PeerLeg::from(leg);
        sessions.track(handle, Some(leg));
        sessions.outbound = Some(Published {
            id: handle.id,
            leg,
            connection: connection.clone(),
        });
        Ok(connection)
    }
}
