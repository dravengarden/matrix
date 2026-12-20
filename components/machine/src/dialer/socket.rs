//! Network adapter for the dialer. Run in the host's direct-routing context
//! with its dedicated public resolver. Binding a source address here does
//! not by itself bypass host policy routing or a DNS interception rule.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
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
    last_edge: Mutex<HashMap<String, IpAddr>>,
}

impl<A: NodeProtocol> SocketConnector<A> {
    /// Supply the physical interface's local addresses (one per IP family).
    /// Tailnet alone follows the overlay's default source selection.
    pub fn new(protocol: A, direct_port: u16, uplink: Vec<IpAddr>) -> Self {
        Self {
            protocol,
            direct_port,
            uplink,
            last_edge: Mutex::default(),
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
        let addresses = edge_candidates(host, answers, &self.last_edge.lock());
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
                self.last_edge.lock().insert(host.to_owned(), ip);
                return Ok(peer);
            }
        }
        anyhow::bail!("no authenticated edge path")
    }
}

fn edge_candidates(
    host: &str,
    answers: impl Iterator<Item = IpAddr>,
    cached: &HashMap<String, IpAddr>,
) -> Vec<IpAddr> {
    let mut addresses: Vec<_> = answers
        .chain(cached.get(host).copied())
        .map(|ip| ip.to_canonical())
        .filter(is_public_candidate)
        .collect();
    addresses.sort_unstable();
    addresses.dedup();
    addresses
}

fn is_overlay(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [100, 64..=127, ..])
}

fn is_peer_address(ip: IpAddr) -> bool {
    !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast()
}

fn direct_ip(ip: IpAddr) -> Result<IpAddr> {
    let ip = ip.to_canonical();
    ensure!(is_peer_address(ip), "invalid direct peer address");
    Ok(ip)
}

fn lan_ip(ip: IpAddr) -> Result<IpAddr> {
    let ip = direct_ip(ip)?;
    if let IpAddr::V4(v4) = ip {
        ensure!(!v4.is_broadcast() && !is_overlay(v4), "invalid LAN address");
    }
    Ok(ip)
}

fn is_public_candidate(ip: &IpAddr) -> bool {
    if !is_peer_address(*ip) {
        return false;
    }
    match *ip {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_documentation()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !is_overlay(ip)
                // The benchmark range is also used for synthetic sing-box DNS answers.
                && !matches!(ip.octets(), [0 | 240.., ..] | [192, 0, 0, _] | [198, 18 | 19, ..])
        }
        IpAddr::V6(ip) => {
            !ip.is_unique_local()
                && !ip.is_unicast_link_local()
                && !matches!(ip.segments(), [0x2001, 0xdb8, ..])
        }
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
                self.physical_socket(SocketAddr::new(lan_ip(ip)?, self.direct_port))
                    .await?
            }
            Target::Tailnet(ip) => TcpStream::connect((direct_ip(ip)?, self.direct_port)).await?,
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

    const HAWK: &str = "hawk-edge.stormbird.xyz";
    const FALCON: &str = "falcon-edge.stormbird.xyz";

    #[test]
    fn dns_failure_uses_each_homes_own_last_good_address() {
        let hawk = IpAddr::from([104, 16, 1, 2]);
        let falcon = IpAddr::from([104, 16, 1, 3]);
        let mut cache = HashMap::from([(HAWK.to_owned(), hawk)]);
        assert!(edge_candidates(FALCON, std::iter::empty(), &cache).is_empty());
        cache.insert(FALCON.to_owned(), falcon);
        assert_eq!(edge_candidates(HAWK, std::iter::empty(), &cache), [hawk]);
        assert_eq!(
            edge_candidates(FALCON, std::iter::empty(), &cache),
            [falcon]
        );
    }

    #[test]
    fn canonicalize_dns_and_cache_before_deduplicating() {
        let good = IpAddr::from([104, 16, 1, 2]);
        let mapped = "::ffff:104.16.1.2".parse().unwrap();
        let cache = HashMap::from([(HAWK.to_owned(), mapped)]);
        assert_eq!(edge_candidates(HAWK, std::iter::empty(), &cache), [good]);
        assert_eq!(
            edge_candidates(HAWK, [mapped, good].into_iter(), &cache),
            [good]
        );
    }

    #[test]
    fn edge_rejects_synthetic_local_overlay_and_documentation_addresses() {
        let cache = HashMap::from([(HAWK.to_owned(), "::ffff:198.18.0.1".parse().unwrap())]);
        let answers = [
            [127, 0, 0, 1].into(),
            [192, 168, 0, 1].into(),
            [169, 254, 1, 1].into(),
            [100, 64, 0, 1].into(),
            [198, 18, 0, 0].into(),
            [198, 19, 255, 255].into(),
            [192, 0, 0, 9].into(),
            [192, 0, 2, 1].into(),
            [198, 51, 100, 1].into(),
            [203, 0, 113, 1].into(),
            "2001:db8::1".parse().unwrap(),
            "::ffff:127.0.0.1".parse().unwrap(),
            "fd00::1".parse().unwrap(),
        ];
        assert!(edge_candidates(HAWK, answers.into_iter(), &cache).is_empty());
    }

    #[test]
    fn direct_targets_filter_mapped_addresses_before_socket_selection() {
        for address in [
            "::1",
            "::",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:0.0.0.0",
            "::ffff:224.0.0.1",
        ] {
            let ip = address.parse().unwrap();
            assert!(direct_ip(ip).is_err(), "{address}");
            assert!(lan_ip(ip).is_err(), "{address}");
        }
        for address in ["100.64.0.0", "::ffff:100.127.255.255"] {
            let ip = address.parse().unwrap();
            assert!(lan_ip(ip).is_err());
            assert_eq!(direct_ip(ip).unwrap(), ip.to_canonical());
        }
        assert!(lan_ip("::ffff:255.255.255.255".parse().unwrap()).is_err());
        assert_eq!(
            lan_ip("::ffff:192.168.0.1".parse().unwrap()).unwrap(),
            IpAddr::from([192, 168, 0, 1])
        );
    }
}
