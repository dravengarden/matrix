//! Reach the Controller through a local forward, for example an SSH tunnel.
//! Only the TCP destination changes. The name in the URL still decides the
//! Host header, the TLS server name and the certificate check.
use anyhow::{Context as _, Result, ensure};
use std::net::SocketAddr;
use std::sync::OnceLock;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{self, handshake::client};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async_tls, connect_async};

static FORWARD: OnceLock<SocketAddr> = OnceLock::new();

fn checked(address: SocketAddr, url: &str) -> Result<SocketAddr> {
    ensure!(
        address.ip().is_loopback() && address.port() != 0,
        "--controller-address takes a loopback address with a port"
    );
    let url = reqwest::Url::parse(url).context("parsing Machine controller URL")?;
    ensure!(
        url.scheme() == "https" && url.port().is_none(),
        "--controller-address needs an https URL without a port"
    );
    Ok(address)
}

/// Once, before the first connection.
pub(super) fn keep(address: Option<SocketAddr>, url: &str) -> Result<()> {
    if let Some(address) = address {
        ensure!(
            FORWARD.set(checked(address, url)?).is_ok(),
            "controller address already set"
        );
        tracing::info!(%address, "Controller reached through a local forward");
    }
    Ok(())
}

type Opened = (WebSocketStream<MaybeTlsStream<TcpStream>>, client::Response);

pub(crate) async fn connect(request: client::Request) -> tungstenite::Result<Opened> {
    connect_at(FORWARD.get().copied(), request).await
}

async fn connect_at(
    forward: Option<SocketAddr>,
    request: client::Request,
) -> tungstenite::Result<Opened> {
    match forward {
        Some(address) => client_async_tls(request, TcpStream::connect(address).await?).await,
        None => connect_async(request).await,
    }
}

pub(super) fn http(url: &reqwest::Url) -> reqwest::ClientBuilder {
    http_at(FORWARD.get().copied(), url)
}

fn http_at(forward: Option<SocketAddr>, url: &reqwest::Url) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    match (forward, url.host_str()) {
        (Some(address), Some(host)) => builder.no_proxy().resolve(host, address),
        _ => builder,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

    #[test]
    fn only_a_loopback_forward_to_an_https_controller_is_accepted() {
        let good = "https://controller.example";
        for address in ["127.0.0.1:18443", "[::1]:18443"] {
            assert!(checked(address.parse().unwrap(), good).is_ok());
        }
        for address in ["127.0.0.1:0", "192.0.2.1:443", "0.0.0.0:443"] {
            assert!(
                checked(address.parse().unwrap(), good).is_err(),
                "{address}"
            );
        }
        let address = "127.0.0.1:18443".parse().unwrap();
        for url in ["http://127.0.0.1:80", "https://controller.example:8443"] {
            assert!(checked(address, url).is_err(), "{url}");
        }
    }

    async fn host_header(listener: tokio::net::TcpListener) -> String {
        let (mut tcp, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(tcp.read_u8().await.unwrap());
        }
        tcp.write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .await
            .unwrap();
        let head = String::from_utf8(head).unwrap().to_lowercase();
        head.lines()
            .find(|line| line.starts_with("host:"))
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn every_kind_of_connection_goes_to_the_forward_under_the_original_name() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let listen = || tokio::net::TcpListener::bind("127.0.0.1:0");
        let server = listen().await.unwrap();
        let forward = Some(server.local_addr().unwrap());
        let seen = tokio::spawn(host_header(server));
        let request = "ws://controller.invalid/x".into_client_request().unwrap();
        assert!(
            connect_at(forward, request).await.is_err(),
            "204 is no upgrade"
        );
        assert_eq!(seen.await.unwrap(), "host: controller.invalid");

        let server = listen().await.unwrap();
        let forward = Some(server.local_addr().unwrap());
        let seen = tokio::spawn(host_header(server));
        let url = reqwest::Url::parse("http://controller.invalid/x").unwrap();
        let client = http_at(forward, &url).build().unwrap();
        assert_eq!(client.get(url).send().await.unwrap().status(), 204);
        assert_eq!(seen.await.unwrap(), "host: controller.invalid");
    }
}
