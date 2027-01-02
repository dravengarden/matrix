//! Where the HTTP clients of the program begin. Limits are those of `clock`:
//! the caller puts `clock::timeout` around an exchange, for the timers of an
//! HTTP client follow the time of the system only.
#![allow(clippy::disallowed_methods)]
use std::time::Duration;

/// A client. A connection may take so long.
pub fn client(connect: Option<Duration>) -> reqwest::ClientBuilder {
    let client = reqwest::Client::builder();
    #[cfg(feature = "simulated")]
    if clock::Clock::current().is_simulated() {
        // No pool: what it keeps has a timer.
        return client
            .unix_socket(sim::door())
            .pool_max_idle_per_host(0)
            .pool_idle_timeout(None);
    }
    match connect {
        Some(limit) => client.connect_timeout(limit),
        None => client,
    }
}

#[cfg(feature = "simulated")]
pub mod sim {
    use std::{cell::OnceCell, io, path::PathBuf};

    thread_local! {
        static WORLD: OnceCell<tempfile::TempDir> = const { OnceCell::new() };
    }

    /// Nobody is behind it until the test takes `world`.
    pub(super) fn door() -> PathBuf {
        WORLD.with(|world| {
            let world = world.get_or_init(|| tempfile::tempdir().expect("a folder"));
            world.path().join("door")
        })
    }

    /// Gets each connection that a client of this simulated program opens,
    /// whatever host it names. A dropped one refuses them.
    pub fn world() -> io::Result<tokio::net::UnixListener> {
        tokio::net::UnixListener::bind(door())
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tasks::test]
    async fn a_simulated_client_reaches_only_what_the_test_puts_there() {
        let client = super::client(Some(std::time::Duration::from_secs(1)));
        let client = client.build().unwrap();
        let ask = || client.get("http://service.invalid/a").send();
        assert!(ask().await.unwrap_err().is_connect());
        let world = super::sim::world().unwrap();
        let (answer, ()) = tokio::join!(ask(), async {
            let (mut stream, _) = world.accept().await.unwrap();
            let mut head = [0; 1024];
            let n = stream.read(&mut head).await.unwrap();
            let head = String::from_utf8_lossy(&head[..n]).to_lowercase();
            assert!(head.contains("host: service.invalid"), "{head}");
            let reply = b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
            stream.write_all(reply).await.unwrap();
        });
        assert_eq!(answer.unwrap().status().as_u16(), 204);
        drop(world);
        assert!(ask().await.unwrap_err().is_connect());
    }
}
