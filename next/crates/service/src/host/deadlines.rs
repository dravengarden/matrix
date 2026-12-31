// The real HTTP driver and body middleware share the test clock. In-memory
// transport lets Tokio advance only when both ends are waiting.
use super::{Router, connection, requests, watch};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::{Duration, Instant, timeout},
};

async fn partial(request: &[u8], seconds: u64, body: bool) -> String {
    let (mut client, server) = tokio::io::duplex(1024);
    let (_shutdown, closing) = watch::channel(false);
    let app = requests(
        Router::new().fallback(|| async { "unexpected" }),
        false,
        |h| h["host"] == "example.test",
        |_| Ok(()),
    );
    client.write_all(request).await.unwrap();
    let start = Instant::now();
    let task = tokio::spawn(connection(server, app, closing));
    if body {
        let mut response = [0; 25];
        timeout(Duration::from_secs(2), client.read_exact(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&response, b"HTTP/1.1 100 Continue\r\n\r\n");
        client.write_all(b"{").await.unwrap();
    }
    let mut reply = String::new();
    timeout(
        Duration::from_secs(seconds + 1),
        client.read_to_string(&mut reply),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(start.elapsed(), Duration::from_secs(seconds));
    task.await.unwrap();
    reply
}

#[tokio::test(start_paused = true)]
async fn incomplete_headers_time_out() {
    let reply = partial(b"GET /healthz HTTP/1.1\r\nHost: ", 75, false).await;
    assert!(!reply.contains("200 OK"));
}

#[tokio::test(start_paused = true)]
async fn incomplete_body_times_out() {
    for (path, seconds) in [
        ("/v1/folders", 30),
        // Before any proof, so it may not hold a place for long.
        ("/api/machine/enroll", 3),
        ("/api/machine/other", 3),
        ("/healthz", 3),
    ] {
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: example.test\r\nContent-Length: 99\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n"
        );
        let reply = partial(head.as_bytes(), seconds, true).await;
        assert!(reply.starts_with("HTTP/1.1 408"), "{path} {reply}");
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_drops_a_page_that_stopped_reading() {
    let (mut client, server) = tokio::io::duplex(128);
    let (shutdown, closing) = watch::channel(false);
    let app = requests(
        Router::new().fallback(|| async { vec![1_u8; 4096] }),
        false,
        |_| true,
        |_| Ok(()),
    );
    let task = tokio::spawn(connection(server, app, closing));
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: example.test\r\n\r\n")
        .await
        .unwrap();
    client.read_exact(&mut [0; 1]).await.unwrap();
    shutdown.send_replace(true);
    timeout(Duration::from_millis(100), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn shutdown_waits_for_the_admitted_write_only() {
    use std::sync::Arc;
    use tokio::sync::Notify;

    let (mut client, server) = tokio::io::duplex(128);
    let (shutdown, closing) = watch::channel(false);
    let entered = Arc::new(Notify::new());
    let recorded = Arc::new(Notify::new());
    let handler = {
        let entered = entered.clone();
        let recorded = recorded.clone();
        move || async move {
            entered.notify_one();
            tokio::time::sleep(Duration::from_secs(1)).await;
            recorded.notify_one();
            vec![1_u8; 4096]
        }
    };
    let app = requests(Router::new().fallback(handler), false, |_| true, |_| Ok(()));
    let task = tokio::spawn(connection(server, app, closing));
    client
        .write_all(b"POST / HTTP/1.1\r\nHost: example.test\r\nContent-Length: 1\r\n\r\nx")
        .await
        .unwrap();
    entered.notified().await;
    shutdown.send_replace(true);
    timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::ZERO, recorded.notified()).await.unwrap();
}
