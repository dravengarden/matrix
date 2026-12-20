//! Network adapter for the dialer. Run in the host's direct-routing context
//! with its dedicated public resolver. Binding a source address here does
//! not by itself bypass host policy routing or a DNS interception rule.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use anyhow::{Result, ensure};
use futures::{StreamExt, stream::FuturesUnordered};
use parking_lot::Mutex;
use tokio::net::{TcpSocket, TcpStream, lookup_host};
use tokio::time::timeout;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async_tls};

use super::{Authenticated, DialConnector, NodeId, Target};

/// These are carriers for Node mTLS, never application transports on their own.
pub enum PeerStream {
    Direct(TcpStream),
    Tunnel(Box<WebSocketStream<MaybeTlsStream<TcpStream>>>),
}

/// Supplied by HomeAdmission. Perform the same pinned Node Key mTLS handshake
/// on TCP and *inside* WSS binary frames. Return the identity established by
/// that handshake, and a handle to the resulting encrypted session.
pub trait NodeProtocol: Sync {
    type Connection: Send + Sync;

    fn authenticate(
        &self,
        expected: &NodeId,
        stream: PeerStream,
    ) -> impl Future<Output = Result<Authenticated<Self::Connection>>> + Send;

    fn probe(&self, connection: &Self::Connection) -> impl Future<Output = Result<()>> + Send;
}

pub struct SocketConnector<A> {
    protocol: A,
    direct_port: u16,
    uplink: Vec<IpAddr>,
    last_edge: Mutex<Option<(String, IpAddr)>>,
}

impl<A: NodeProtocol> SocketConnector<A> {
    /// Supply the physical interface's local addresses (one per IP family).
    /// Tailnet alone follows the overlay's default source selection.
    pub fn new(protocol: A, direct_port: u16, uplink: Vec<IpAddr>) -> Self {
        Self {
            protocol,
            direct_port,
            uplink,
            last_edge: Mutex::new(None),
        }
    }

    async fn physical_socket(&self, remote: SocketAddr) -> Result<TcpStream> {
        let Some(&local) = self
            .uplink
            .iter()
            .find(|ip| ip.is_ipv4() == remote.is_ipv4())
        else {
            anyhow::bail!("no matching uplink")
        };
        ensure!(
            !local.is_unspecified() && !local.is_loopback(),
            "invalid uplink"
        );
        let socket = if local.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        socket.bind(SocketAddr::new(local, 0))?;
        Ok(socket.connect(remote).await?)
    }

    async fn tunnel(&self, host: &str, ip: IpAddr) -> Result<PeerStream> {
        let tcp = self.physical_socket(SocketAddr::new(ip, 443)).await?;
        // Perform exactly one HTTPS upgrade. Preserve Host and SNI even on a
        // cached DNS answer. client_async_tls rejects redirects.
        let (ws, _) = client_async_tls(format!("wss://{host}/"), tcp).await?;
        Ok(PeerStream::Tunnel(Box::new(ws)))
    }

    async fn edge(&self, node: &NodeId, host: &str) -> Result<Authenticated<A::Connection>> {
        super::validate_edge(node, host)?;
        let answers = timeout(Duration::from_secs(2), lookup_host((host, 443)))
            .await
            .ok()
            .and_then(Result::ok)
            .into_iter()
            .flatten()
            .map(|addr| addr.ip());
        let addresses = edge_candidates(host, answers, self.last_edge.lock().as_ref());
        let mut attempts: FuturesUnordered<_> = addresses
            .into_iter()
            .map(|ip| async move {
                let stream = self.tunnel(host, ip).await?;
                let peer = self.protocol.authenticate(node, stream).await?;
                ensure!(peer.peer == *node, "wrong authenticated edge peer");
                Ok::<_, anyhow::Error>((ip, peer))
            })
            .collect();
        while let Some(result) = attempts.next().await {
            if let Ok((ip, peer)) = result {
                *self.last_edge.lock() = Some((host.to_owned(), ip));
                return Ok(peer);
            }
        }
        anyhow::bail!("no authenticated edge path")
    }
}

fn edge_candidates(
    host: &str,
    answers: impl Iterator<Item = IpAddr>,
    cached: Option<&(String, IpAddr)>,
) -> Vec<IpAddr> {
    let last_good = cached.filter(|(name, _)| name == host).map(|(_, ip)| *ip);
    let mut addresses: Vec<_> = answers
        .chain(last_good)
        .filter(is_public_candidate)
        .collect();
    addresses.sort_unstable();
    addresses.dedup();
    addresses
}

fn is_public_candidate(ip: &IpAddr) -> bool {
    let ip = ip.to_canonical();
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !matches!(ip.octets(), [0 | 240.., ..] | [100, 64..=127, ..])
        }
        IpAddr::V6(ip) => !ip.is_unique_local() && !ip.is_unicast_link_local(),
    }
}

impl<A: NodeProtocol> DialConnector for SocketConnector<A> {
    type Connection = A::Connection;

    async fn connect(
        &self,
        node: &NodeId,
        target: Target<'_>,
    ) -> Result<Authenticated<Self::Connection>> {
        let tcp = match target {
            Target::Lan(ip) => {
                self.physical_socket(SocketAddr::new(ip, self.direct_port))
                    .await?
            }
            Target::Tailnet(ip) => TcpStream::connect((ip, self.direct_port)).await?,
            Target::CloudflareEdge(host) => return self.edge(node, host).await,
        };
        self.protocol
            .authenticate(node, PeerStream::Direct(tcp))
            .await
    }

    async fn probe(&self, connection: &Self::Connection) -> Result<()> {
        self.protocol.probe(connection).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_answers_are_home_scoped_and_never_route_to_local_or_overlay_addresses() {
        let host = "hawk-edge.stormbird.xyz";
        let good = IpAddr::from([104, 16, 1, 2]);
        let cache = Some(&(host.to_owned(), good));
        assert_eq!(edge_candidates(host, std::iter::empty(), cache), [good]);
        assert!(edge_candidates("falcon-edge.stormbird.xyz", std::iter::empty(), cache).is_empty());
        let answers = [
            good,
            [127, 0, 0, 1].into(),
            [192, 168, 0, 1].into(),
            [169, 254, 1, 1].into(),
            [100, 64, 0, 1].into(),
            "::ffff:127.0.0.1".parse().unwrap(),
            "fd00::1".parse().unwrap(),
        ];
        assert_eq!(edge_candidates(host, answers.into_iter(), cache), [good]);
    }
}
