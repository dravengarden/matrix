//! One dialer per logical peer (req-ca5303/4). The host supplies verified
//! netmap hints and owns the heartbeat loop. No route is part of an Agent
//! request, and connecting never sends or replays an application operation.

mod socket;
#[cfg(test)]
mod tests;

use std::{net::IpAddr, time::Duration};

use anyhow::{Result, ensure};
use futures::{StreamExt, stream::FuturesUnordered};
use serde::Serialize;
use tokio::time::{Instant, sleep, timeout};

pub use socket::{NodeProtocol, PeerStream, SocketConnector};

const LAN_HEAD_START: Duration = Duration::from_millis(200);
const DIRECT_TIMEOUT: Duration = Duration::from_secs(2);
const EDGE_TIMEOUT: Duration = Duration::from_secs(8);
const STABILITY: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct NodeId(pub String);

/// Only the two Homes have public ingress. An outbound-only node has no edge.
#[derive(Clone, Debug, Default)]
pub struct NodeEndpoints {
    pub lan_ips: Vec<IpAddr>,
    pub tailnet_ip: Option<IpAddr>,
    pub edge_hostname: Option<String>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NetworkContext {
    pub on_cellular: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Leg {
    Lan,
    Tailnet,
    CloudflareEdge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackReason {
    TailnetAbsent,
    TailnetFailed,
    TailnetTimeout,
    LivenessFailed,
    LivenessTimeout,
}

/// Explicit inspection only. The streak counts probes of the same preferred
/// path while on Edge, never ordinary traffic or successful Edge heartbeats.
#[derive(Clone, Debug, Serialize)]
pub struct TransportSnapshot {
    pub node_id: NodeId,
    pub active_leg: Option<Leg>,
    pub last_probe_latency_ms: Option<u64>,
    pub consecutive_healthy_probes: u32,
    pub fallback_reason: Option<FallbackReason>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target<'a> {
    Lan(IpAddr),
    Tailnet(IpAddr),
    CloudflareEdge(&'a str),
}

/// The identity must come from the authenticated peer, never an address,
/// a claimed name or the outer WSS server certificate.
pub struct Authenticated<C> {
    pub peer: NodeId,
    pub connection: C,
}

pub trait DialConnector: Sync {
    type Connection: Send + Sync;

    /// Cancellation drops a losing attempt, including its socket.
    fn connect(
        &self,
        node: &NodeId,
        target: Target<'_>,
    ) -> impl Future<Output = Result<Authenticated<Self::Connection>>> + Send;

    /// Require a fresh response on this exact session. Opening a new socket
    /// or successfully writing a ping cannot detect a half-open connection.
    fn probe(&self, connection: &Self::Connection) -> impl Future<Output = Result<()>> + Send;
}

struct Winner<C> {
    leg: Leg,
    connection: C,
    reason: Option<FallbackReason>,
}

pub struct MatrixDialer<P: DialConnector> {
    connector: P,
    endpoints: NodeEndpoints,
    probe_timeout: Duration,
    active: Option<P::Connection>,
    stable_since: Option<(Leg, Instant)>,
    health: TransportSnapshot,
}

fn validate_edge(node_id: &NodeId, host: &str) -> Result<()> {
    ensure!(
        matches!(
            (node_id.0.as_str(), host),
            ("hawk", "hawk-edge.stormbird.xyz") | ("falcon", "falcon-edge.stormbird.xyz")
        ),
        "invalid Home edge binding"
    );
    Ok(())
}

impl<P: DialConnector> MatrixDialer<P> {
    pub fn new(node_id: NodeId, endpoints: NodeEndpoints, connector: P) -> Result<Self> {
        if let Some(host) = endpoints.edge_hostname.as_deref() {
            validate_edge(&node_id, host)?;
        }
        Ok(Self {
            connector,
            endpoints,
            probe_timeout: Duration::from_secs(10),
            active: None,
            stable_since: None,
            health: TransportSnapshot {
                node_id,
                active_leg: None,
                last_probe_latency_ms: None,
                consecutive_healthy_probes: 0,
                fallback_reason: None,
            },
        })
    }

    /// Reserve time for a full redial (200 ms + 2 s + 8 s) within retention.
    pub fn set_probe_timeout(&mut self, duration: Duration) -> Result<()> {
        ensure!(
            !duration.is_zero() && duration <= Duration::from_secs(15),
            "invalid probe timeout"
        );
        self.probe_timeout = duration;
        Ok(())
    }

    pub fn snapshot(&self) -> TransportSnapshot {
        self.health.clone()
    }

    /// Return the existing authenticated handle until explicitly disconnected
    /// or a heartbeat fails.
    pub async fn dial(&mut self, network: NetworkContext) -> Result<&P::Connection> {
        if self.active.is_none() {
            let winner = self.race(network, true).await?;
            self.health.active_leg = Some(winner.leg);
            self.health.fallback_reason = winner.reason;
            self.active = Some(winner.connection);
        }
        Ok(self.active.as_ref().expect("connected"))
    }

    pub fn disconnect(&mut self) {
        self.active = None;
        self.health.active_leg = None;
        self.health.fallback_reason = None;
        self.reset_streak();
    }

    /// Called by the heartbeat loop. On failure discard the stale handle
    /// before redialing. Return true when the host must adopt a new handle.
    pub async fn check_liveness(&mut self, network: NetworkContext) -> Result<bool> {
        let Some(active) = self.active.as_ref() else {
            self.dial(network).await?;
            return Ok(true);
        };
        let start = Instant::now();
        let result = timeout(self.probe_timeout, self.connector.probe(active)).await;
        self.health.last_probe_latency_ms = Some(start.elapsed().as_millis() as u64);
        let reason = match result {
            Ok(Ok(())) => return Ok(false),
            Ok(Err(_)) => FallbackReason::LivenessFailed,
            Err(_) => FallbackReason::LivenessTimeout,
        };
        self.disconnect();
        let redial = self.dial(network).await.map(|_| true);
        if redial.is_err() || self.health.active_leg == Some(Leg::CloudflareEdge) {
            self.health.fallback_reason = Some(reason);
        }
        redial
    }

    /// One background maintenance tick. Signal a planned reconnect without
    /// disrupting an active Edge session or migrating in-flight operations.
    pub async fn probe_preferred(&mut self, network: NetworkContext) -> Option<Leg> {
        if self.health.active_leg != Some(Leg::CloudflareEdge) {
            return None;
        }
        let start = Instant::now();
        let result = self.race(network, false).await;
        self.health.last_probe_latency_ms = Some(start.elapsed().as_millis() as u64);
        let Ok(winner) = result else {
            self.reset_streak();
            return None;
        };
        let leg = winner.leg;
        let since = match self.stable_since {
            Some((previous, since)) if previous == leg => since,
            _ => {
                self.health.consecutive_healthy_probes = 0;
                let now = Instant::now();
                self.stable_since = Some((leg, now));
                now
            }
        };
        let count = &mut self.health.consecutive_healthy_probes;
        *count = count.saturating_add(1);
        (*count >= 3 && since.elapsed() >= STABILITY).then_some(leg)
    }

    fn reset_streak(&mut self) {
        self.stable_since = None;
        self.health.consecutive_healthy_probes = 0;
    }

    async fn verified(&self, target: Target<'_>) -> Result<P::Connection> {
        let peer = self.connector.connect(&self.health.node_id, target).await?;
        ensure!(peer.peer == self.health.node_id, "wrong authenticated node");
        Ok(peer.connection)
    }

    async fn lan(&self) -> Result<Winner<P::Connection>> {
        let mut attempts: FuturesUnordered<_> = self
            .endpoints
            .lan_ips
            .iter()
            .map(|&ip| self.verified(Target::Lan(ip)))
            .collect();
        while let Some(result) = attempts.next().await {
            if let Ok(connection) = result {
                return Ok(Winner {
                    leg: Leg::Lan,
                    connection,
                    reason: None,
                });
            }
        }
        anyhow::bail!("no authenticated LAN path")
    }

    async fn remote(&self, allow_edge: bool) -> Result<Winner<P::Connection>> {
        let reason = if let Some(ip) = self.endpoints.tailnet_ip {
            match timeout(DIRECT_TIMEOUT, self.verified(Target::Tailnet(ip))).await {
                Ok(Ok(connection)) => {
                    return Ok(Winner {
                        leg: Leg::Tailnet,
                        connection,
                        reason: None,
                    });
                }
                Ok(Err(_)) => FallbackReason::TailnetFailed,
                Err(_) => FallbackReason::TailnetTimeout,
            }
        } else {
            FallbackReason::TailnetAbsent
        };
        ensure!(allow_edge, "no authenticated preferred path");
        let Some(host) = self.endpoints.edge_hostname.as_deref() else {
            anyhow::bail!("no Home edge")
        };
        let connection =
            timeout(EDGE_TIMEOUT, self.verified(Target::CloudflareEdge(host))).await??;
        Ok(Winner {
            leg: Leg::CloudflareEdge,
            connection,
            reason: Some(reason),
        })
    }

    async fn race(
        &self,
        network: NetworkContext,
        allow_edge: bool,
    ) -> Result<Winner<P::Connection>> {
        if network.on_cellular || self.endpoints.lan_ips.is_empty() {
            return self.remote(allow_edge).await;
        }
        // Keep a late LAN success eligible while Tailnet connects. An early
        // error on either side must not cancel the other side of the race.
        let lan = timeout(DIRECT_TIMEOUT, self.lan());
        let remote = async {
            sleep(LAN_HEAD_START).await;
            self.remote(allow_edge).await
        };
        tokio::pin!(lan, remote);
        tokio::select! {
            biased;
            local = &mut lan => match local {
                Ok(Ok(winner)) => Ok(winner),
                _ => remote.await,
            },
            other = &mut remote => match other {
                Ok(winner) => Ok(winner),
                Err(error) => lan.await.ok().and_then(Result::ok).ok_or(error),
            },
        }
    }
}
