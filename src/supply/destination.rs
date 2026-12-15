//! Only a complete chain from the host resolver can authorize a connection.
//! Each operation gets a fresh client with a single pinned socket address.
use anyhow::{Context, Result, ensure};
use url::Url;
mod resolver;
use crate::supply_descriptor::destination::canonical;
#[cfg(test)]
pub(super) use crate::supply_descriptor::destination::parse;
pub(super) use crate::supply_descriptor::destination::pin;
pub use crate::supply_descriptor::destination::{Resolution, Resolver};
pub use resolver::HostResolver;
pub(super) fn client(url: &Url, resolver: &impl Resolver) -> Result<reqwest::Client> {
    let address = pin(url, resolver)?;
    Ok(single_request()
        .https_only(true)
        .resolve(url.host_str().context("missing host")?, address)
        .build()?)
}
pub(super) fn accept(status: reqwest::StatusCode) -> Result<()> {
    ensure!(
        status.is_success(),
        "provider response refused: {}",
        status.as_u16()
    );
    Ok(())
}

fn single_request() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(0)
        .timeout(std::time::Duration::from_secs(90))
}

#[tokio::test]
async fn redirect_never_forwards_credentials() -> Result<()> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        assert!(
            rustls::crypto::ring::default_provider()
                .install_default()
                .is_ok()
        );
    }
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    let server = TcpListener::bind("127.0.0.1:0").await?;
    let address = server.local_addr()?;
    let fixture = async {
        let (mut socket, _) = server.accept().await?;
        let mut bytes = [0; 2048];
        let n = socket.read(&mut bytes).await?;
        assert!(
            std::str::from_utf8(&bytes[..n])?
                .to_lowercase()
                .contains("authorization: bearer fixture")
        );
        socket.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://{address}/forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
        Ok::<_, anyhow::Error>(())
    };
    let request = single_request()
        .timeout(std::time::Duration::from_secs(2))
        .build()?
        .post(format!("http://{address}/api"))
        .bearer_auth("fixture")
        .send();
    let (result, reply) = tokio::join!(fixture, request);
    result?;
    let status = reply?.status();
    assert_eq!(status, reqwest::StatusCode::FOUND);
    assert!(accept(status).is_err());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), server.accept())
            .await
            .is_err()
    );
    Ok(())
}
