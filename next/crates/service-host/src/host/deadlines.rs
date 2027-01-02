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
        || false,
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
        || false,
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
    let app = requests(
        || false,
        Router::new().fallback(handler),
        false,
        |_| true,
        |_| Ok(()),
    );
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

const POST: &[u8] = b"POST / HTTP/1.1\r\nHost: example.test\r\nContent-Length: 1\r\n\r\nx";

#[tokio::test]
async fn disconnected_write_still_holds_the_drain_until_commit() {
    let (mut client, server) = tokio::io::duplex(128);
    let (shutdown, closing) = watch::channel(false);
    let (entered, mut admission) = tokio::sync::mpsc::channel(1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("effects");
    let file = path.clone();
    let commit = std::sync::Arc::new(tokio::sync::Notify::new());
    let released = commit.clone();
    let handler = move || async move {
        entered.send(()).await.unwrap();
        released.notified().await;
        tokio::task::spawn_blocking(move || {
            let db = rusqlite::Connection::open(file).unwrap();
            db.execute_batch(
                "BEGIN; CREATE TABLE IF NOT EXISTS effects(n); INSERT INTO effects VALUES(1); COMMIT;"
            ).unwrap();
        })
        .await
        .unwrap();
        "receipt"
    };
    let app = requests(
        || false,
        Router::new().fallback(handler),
        false,
        |_| true,
        |_| Ok(()),
    );
    let task = tokio::spawn(connection(server, app, closing));
    client.write_all(POST).await.unwrap();
    assert_eq!(admission.recv().await, Some(()));
    drop(client);
    // The connection must still own the admitted request after EOF.
    let drain = tokio::spawn(super::drain(shutdown));
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert!(!drain.is_finished());
    commit.notify_one();
    drain.await.unwrap();
    let count = tokio::task::spawn_blocking(move || {
        assert!(path.is_file(), "drain returned before commit");
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row("SELECT count(*) FROM effects", [], |r| r.get::<_, i64>(0))
            .unwrap()
    })
    .await
    .unwrap();
    assert_eq!(count, 1);
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn shutdown_flushes_a_committed_receipt() {
    let (mut client, server) = tokio::io::duplex(128);
    let (shutdown, closing) = watch::channel(false);
    let app = requests(
        || false,
        Router::new().fallback(|| async { "receipt".repeat(512) }),
        false,
        |_| true,
        |_| Ok(()),
    );
    let task = tokio::spawn(connection(server, app, closing));
    client.write_all(POST).await.unwrap();
    client.read_exact(&mut [0; 1]).await.unwrap();
    shutdown.send_replace(true);
    let mut rest = Vec::new();
    loop {
        // Slow but progressing for much longer than the nonreader allowance.
        tokio::time::sleep(Duration::from_millis(10)).await;
        if client.read_buf(&mut rest).await.unwrap() == 0 {
            break;
        }
    }
    assert!(rest.ends_with("receipt".repeat(512).as_bytes()));
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn nonreader_cannot_cut_another_reply_or_hold_shutdown() {
    let (shutdown, closing) = watch::channel(false);
    let app = requests(
        || false,
        Router::new().fallback(|| async { "receipt".repeat(512) }),
        false,
        |_| true,
        |_| Ok(()),
    );
    let mut clients = Vec::new();
    for _ in 0..2 {
        let (mut client, server) = tokio::io::duplex(128);
        tokio::spawn(connection(server, app.clone(), closing.clone()));
        client.write_all(POST).await.unwrap();
        client.read_exact(&mut [0; 1]).await.unwrap();
        clients.push(client);
    }
    drop(closing);
    let start = Instant::now();
    let drain = tokio::spawn(super::drain(shutdown));
    tokio::time::sleep(Duration::from_millis(5)).await;
    let mut rest = String::new();
    clients[1].read_to_string(&mut rest).await.unwrap();
    assert!(rest.ends_with(&"receipt".repeat(512)));
    drain.await.unwrap();
    assert!(start.elapsed() <= Duration::from_millis(100));
}

#[tokio::test(start_paused = true)]
async fn shutdown_ends_streams_with_the_terminal_chunk() {
    for path in ["/v1/watch", "/v1/transcript/follow"] {
        let (mut client, server) = tokio::io::duplex(32);
        let (shutdown, closing) = watch::channel(false);
        let stop = closing.clone();
        let handler = move || async move {
            use futures_util::{StreamExt, stream};
            let mut end = stop;
            axum::body::Body::from_stream(
                stream::once(async { Ok::<_, std::convert::Infallible>("{}\n") })
                    .chain(stream::pending())
                    .take_until(async move {
                        let _ = end.changed().await;
                    }),
            )
        };
        let app = requests(
            || false,
            Router::new().fallback(handler),
            false,
            |_| true,
            |_| Ok(()),
        );
        let task = tokio::spawn(connection(server, app, closing));
        client
            .write_all(format!("POST {path} HTTP/1.1\r\nHost: example.test\r\n\r\n").as_bytes())
            .await
            .unwrap();
        client.read_exact(&mut [0; 1]).await.unwrap();
        shutdown.send_replace(true);
        tokio::time::sleep(Duration::from_millis(5)).await;
        let mut rest = String::new();
        client.read_to_string(&mut rest).await.unwrap();
        assert!(rest.ends_with("0\r\n\r\n"), "{path}: {rest:?}");
        task.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn gateway_drain_refuses_a_body_that_arrives_late() {
    let (mut client, server) = tokio::io::duplex(512);
    let (_shutdown, closing) = watch::channel(false);
    let (gate, draining) = watch::channel(false);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let app = requests(
        move || *draining.borrow(),
        Router::new().fallback(move || async move {
            tx.send(()).await.unwrap();
        }),
        false,
        |_| true,
        |_| Ok(()),
    );
    let task = tokio::spawn(connection(server, app, closing));
    client.write_all(b"POST / HTTP/1.1\r\nHost: example.test\r\nContent-Length: 1\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n").await.unwrap();
    client.read_exact(&mut [0; 25]).await.unwrap();
    gate.send_replace(true);
    client.write_all(b"x").await.unwrap();
    let mut reply = String::new();
    client.read_to_string(&mut reply).await.unwrap();
    task.await.unwrap();
    assert_eq!(rx.recv().await, None);
    assert!(reply.starts_with("HTTP/1.1 503"));
}

/// What a viewer, a slot or a permit is for its handler: given back on drop.
struct Held(std::sync::Arc<std::sync::atomic::AtomicUsize>);
impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[tokio::test(start_paused = true)]
async fn only_a_write_goes_on_when_its_client_leaves() {
    use std::sync::{Arc, atomic::Ordering};
    for (line, write) in [
        // The display of a browser is taken while the Machine still answers.
        ("GET /v1/machine-browser/a/stream?takeover=true", false),
        ("GET /api/machine/connect", false),
        ("GET /v1/checks/n-a", false),
        ("POST /v1/tree", false),
        ("POST /v1/files", false),
        ("POST /v1/watch", false),
        ("POST /v1/transcript/follow", false),
        ("POST /v1/activity", false),
        ("POST /accounts/other/v1/transcript", false),
        ("POST /v1/activity/stop", true),
        ("POST /v1/queue/lease", true),
        ("POST /v1/machine-browser/a/hibernate", true),
        ("POST /v1/checks/n-a", true),
        ("PUT /v1/uploads/a", true),
        ("DELETE /v1/translation/documents/a", true),
        // A route that nobody has sorted in.
        ("POST /v1/something/new", true),
    ] {
        let (mut client, server) = tokio::io::duplex(1024);
        let (_shutdown, closing) = watch::channel(false);
        let (given, done) = (
            Arc::<std::sync::atomic::AtomicUsize>::default(),
            Arc::default(),
        );
        let (entered, mut admission) = tokio::sync::mpsc::channel(1);
        let commit = Arc::new(tokio::sync::Notify::new());
        let (held, wrote, released) = (given.clone(), Arc::clone(&done), commit.clone());
        let handler = move || async move {
            let _held = Held(held);
            entered.send(()).await.unwrap();
            released.notified().await;
            let wrote: Arc<std::sync::atomic::AtomicUsize> = wrote;
            wrote.fetch_add(1, Ordering::SeqCst);
        };
        let app = requests(
            || false,
            Router::new().fallback(handler),
            false,
            |_| true,
            |_| Ok(()),
        );
        let task = tokio::spawn(connection(server, app, closing));
        let request =
            format!("{line} HTTP/1.1\r\nHost: example.test\r\nContent-Length: 1\r\n\r\nx");
        client.write_all(request.as_bytes()).await.unwrap();
        admission.recv().await.unwrap();
        drop(client);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(given.load(Ordering::SeqCst), usize::from(!write), "{line}");
        commit.notify_one();
        task.await.unwrap();
        assert_eq!(done.load(Ordering::SeqCst), usize::from(write), "{line}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_command_that_only_reads_ends_with_its_client() {
    use crate::generated::{
        Lookup, LookupTag, Problem, Rename, RenameTag, Request as Command, Response,
    };
    use crate::http::{Backend, Caller};
    struct Slow(tokio::sync::mpsc::Sender<()>);
    impl Backend for Slow {
        async fn execute(&self, _: Caller, _: Command) -> Result<Response, Problem> {
            self.0.send(()).await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
            Err(crate::problem("operation", "never accepted", ""))
        }
    }
    let read = Command::Lookup(Lookup {
        tag: LookupTag::Lookup,
        session: "n-a".into(),
        operation: "one".into(),
    });
    let write = Command::Rename(Rename {
        tag: RenameTag::Rename,
        session: "n-a".into(),
        operation: "two".into(),
        title: "hello".into(),
    });
    for (command, waits) in [(read, false), (write, true)] {
        let body = serde_json::to_string(&command).unwrap();
        let (mut client, server) = tokio::io::duplex(1024);
        let (_shutdown, closing) = watch::channel(false);
        let (entered, mut admission) = tokio::sync::mpsc::channel(1);
        let person = Caller::Person {
            subject: "reader".into(),
        };
        let app = requests(
            || false,
            crate::http::router(Slow(entered)).layer(axum::Extension(person)),
            false,
            |_| true,
            |_| Ok(()),
        );
        let task = tokio::spawn(connection(server, app, closing));
        let request = format!(
            "POST {} HTTP/1.1\r\nHost: example.test\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            crate::PATH,
            body.len()
        );
        client.write_all(request.as_bytes()).await.unwrap();
        admission.recv().await.unwrap();
        drop(client);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(!task.is_finished(), waits, "{body}");
        task.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_waits_for_an_answer_that_is_still_being_packed() {
    use axum::middleware::{Next, from_fn};
    let (mut client, server) = tokio::io::duplex(128);
    let (shutdown, closing) = watch::channel(false);
    let (packing, mut started) = tokio::sync::mpsc::channel(1);
    let app = requests(
        || false,
        Router::new().fallback(|| async { "whole" }),
        false,
        |_| true,
        |_| Ok(()),
    )
    // Where `transfers::limit` packs, outside of the handler.
    .layer(from_fn(move |req: axum::extract::Request, next: Next| {
        let packing = packing.clone();
        async move {
            let response = next.run(req).await;
            packing.send(()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(500)).await;
            response
        }
    }));
    let task = tokio::spawn(connection(server, app, closing));
    client.write_all(POST).await.unwrap();
    started.recv().await.unwrap();
    shutdown.send_replace(true);
    let mut reply = String::new();
    client.read_to_string(&mut reply).await.unwrap();
    assert!(reply.ends_with("whole"), "{reply:?}");
    task.await.unwrap();
}
