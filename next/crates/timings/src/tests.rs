use super::*;
use axum::{response::IntoResponse, routing::get};
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};
use tower::ServiceExt;

thread_local! {
    static SPENT: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}
/// The time in the fake database of this thread.
fn clock() -> (Duration, Duration) {
    (Duration::ZERO, SPENT.get())
}
fn database(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
    SPENT.set(SPENT.get() + Duration::from_millis(ms));
}

/// A collector that answers one report and hands out its records.
async fn collected(listener: &UnixListener) -> Vec<Value> {
    let (mut line, _) = listener.accept().await.unwrap();
    let mut text = Vec::new();
    loop {
        let mut part = vec![0; 1 << 16];
        let n = line.read(&mut part).await.unwrap();
        text.extend_from_slice(&part[..n]);
        // The body is one JSON object, so only its end can close it.
        if text.ends_with(b"}")
            && let whole = String::from_utf8_lossy(&text)
            && let Some((_, body)) = whole.split_once("\r\n\r\n")
            && let Ok(body) = serde_json::from_str::<Value>(body)
        {
            line.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            return body["resourceLogs"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|r| r["scopeLogs"][0]["logRecords"].as_array().unwrap().clone())
                .collect();
        }
    }
}

fn field(log: &Value, name: &str) -> Value {
    let all = log["attributes"].as_array().unwrap();
    let value = &all.iter().find(|a| a["key"] == name).unwrap()["value"];
    value.as_object().unwrap().values().next().unwrap().clone()
}
fn number(log: &Value, name: &str) -> f64 {
    let value = field(log, name);
    value
        .as_f64()
        .unwrap_or_else(|| value.as_str().unwrap().parse().unwrap())
}

const TRACE: &str = "0af7651916cd43dd8448eb211c80319c";
const SPAN: &str = "b7ad6b7169203331";
const SESSION: &str = "n-2f1c9a52-7a1e-4d0b-9f63-0c5d8be1a7f4";

fn ask(path: &str) -> Request {
    Request::get(path)
        .header("traceparent", format!("00-{TRACE}-{SPAN}-01"))
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn a_request_is_reported_with_its_template_database_and_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let app = Router::new()
        .route(
            "/v1/items/{id}",
            get(|| async {
                // As the service does: a task of its own, and blocking work in it.
                tokio::spawn(carry(async {
                    assert_eq!(runtime::current_trace().as_deref(), Some(TRACE));
                    database(20);
                    tokio::task::spawn_blocking(carry_call(|| {
                        assert_eq!(runtime::current_trace().as_deref(), Some(TRACE));
                        database(30)
                    }))
                    .await
                    .unwrap();
                }))
                .await
                .unwrap();
                "12345"
            }),
        )
        .route("/healthz", get(|| async { "ok" }));
    let app = Timings::start(socket, clock).watch(app);
    app.clone().oneshot(ask("/healthz")).await.unwrap();
    let reply = app
        .oneshot(ask("/v1/items/n-secret?q=words"))
        .await
        .unwrap();
    assert_eq!(reply.body().size_hint().exact(), Some(5));
    let body = axum::body::to_bytes(reply.into_body(), 10).await.unwrap();
    assert_eq!(&body[..], b"12345");

    let logs = collected(&listener).await;
    assert_eq!(logs.len(), 1, "{logs:?}");
    let log = &logs[0];
    assert_eq!(log["traceId"], TRACE);
    assert_eq!(log["spanId"], SPAN);
    assert_eq!(field(log, "http.route"), "/v1/items/{id}");
    assert_eq!(field(log, "outcome"), "ok");
    assert_eq!(number(log, "bytes"), 5.0);
    assert!(number(log, "db_ms") >= 50.0, "{log}");
    assert!(number(log, "duration_ms") >= number(log, "first_byte_ms"));
    assert!(!log.to_string().contains("secret") && !log.to_string().contains("words"));
}

#[tokio::test]
async fn a_request_behind_a_held_thread_says_how_long_it_may_have_waited() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    // The length is announced, the stream itself does not know it.
    let stream = || async {
        let body = Body::from_stream(futures_util::stream::iter([Ok::<_, std::io::Error>(
            "12345",
        )]));
        ([("content-length", "5")], body).into_response()
    };
    let app = Router::new().route("/stream", get(stream));
    let app = Timings::start(socket, clock).watch(app);
    tokio::time::sleep(Duration::from_millis(20)).await;
    app.clone().oneshot(ask("/stream")).await.unwrap();
    std::thread::sleep(Duration::from_millis(400));
    let reply = app.oneshot(ask("/stream")).await.unwrap();
    let mut body = reply.into_body().into_data_stream();
    assert_eq!(
        futures_util::StreamExt::next(&mut body)
            .await
            .unwrap()
            .unwrap(),
        "12345"
    );
    drop(body);
    let logs = collected(&listener).await;
    assert_eq!(number(&logs[0], "thread_wait_ms"), 0.0);
    let waited = number(&logs[1], "thread_wait_ms");
    assert!((250.0..450.0).contains(&waited), "{waited}");
    assert_eq!(field(&logs[0], "outcome"), "aborted");
    assert_eq!(field(&logs[1], "outcome"), "ok");
}

#[tokio::test]
async fn a_client_that_leaves_is_reported_as_aborted() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let app = Router::new()
        .route("/v1/never", get(std::future::pending::<()>))
        .route("/v1/unread", get(|| async { "text" }))
        .route("/v1/empty", get(|| async { StatusCode::NO_CONTENT }))
        .route(
            "/v1/broken",
            get(|| async { StatusCode::BAD_GATEWAY.into_response() }),
        );
    let app = Timings::start(socket, clock).watch(app);
    let waiting = tokio::time::timeout(
        Duration::from_millis(10),
        app.clone().oneshot(ask("/v1/never")),
    );
    assert!(waiting.await.is_err());
    for path in ["/v1/unread", "/v1/empty", "/v1/broken"] {
        drop(app.clone().oneshot(ask(path)).await.unwrap());
    }
    let logs = collected(&listener).await;
    let seen: Vec<_> = logs
        .iter()
        .map(|l| {
            (
                field(l, "http.route"),
                field(l, "outcome"),
                l["severityNumber"].clone(),
            )
        })
        .map(|(a, b, c)| format!("{} {} {c}", a.as_str().unwrap(), b.as_str().unwrap()))
        .collect();
    assert_eq!(
        seen,
        [
            "/v1/never aborted 9",
            "/v1/unread aborted 9",
            "/v1/empty ok 9",
            "/v1/broken ok 17"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_dead_or_silent_collector_costs_a_request_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let silent = dir.path().join("silent.sock");
    // It takes the connection and never answers.
    let _listener = UnixListener::bind(&silent).unwrap();
    for socket in [dir.path().join("absent.sock"), silent] {
        let app =
            Timings::start(socket, clock).watch(Router::new().route("/", get(|| async { "text" })));
        let start = tokio::time::Instant::now();
        // Many more than the queue holds.
        for _ in 0..5000 {
            let reply = app.clone().oneshot(ask("/")).await.unwrap();
            assert_eq!(reply.status(), 200);
            axum::body::to_bytes(reply.into_body(), 10).await.unwrap();
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
    }
}

#[tokio::test]
async fn what_was_lost_is_counted_once_the_collector_is_back() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let app = Timings::start(socket.clone(), clock)
        .watch(Router::new().route("/", get(|| async { "text" })));
    for _ in 0..3000 {
        app.clone().oneshot(ask("/")).await.unwrap();
    }
    let listener = UnixListener::bind(&socket).unwrap();
    let logs = collected(&listener).await;
    let lost = logs.iter().find(|l| l["eventName"] == "timings.lost");
    assert!(number(lost.unwrap(), "records") > 0.0);
}

fn report(extra: Value) -> Vec<u8> {
    let mut event = json!({"tag":"asked","n":1,"at":1000,"trace":TRACE,"span":SPAN,
        "route":"transcript","session":SESSION,"ms":40,"outcome":"ok"});
    for (name, value) in extra.as_object().unwrap() {
        event[name] = value.clone();
    }
    json!({"page":SPAN,"sent":6000,"build":"0123456789ab","engine":"webkit","platform":"ios",
        "dropped":0,"events":[event]})
    .to_string()
    .into_bytes()
}

#[tokio::test]
async fn a_page_reports_ids_and_numbers_but_no_text() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let timings = Timings::start(socket, clock);
    for bad in [
        json!({"route": "uploads/0af765"}),
        json!({"route": "transcript?session=n"}),
        json!({"reason": "A title of a session"}),
        json!({"session": "n-1 and more"}),
        json!({"text": "private"}),
        json!({"ms": -1}),
    ] {
        assert_eq!(timings.report(None, &HeaderMap::new(), &report(bad)), 422);
    }
    assert_eq!(
        timings.report(None, &HeaderMap::new(), &vec![b' '; LIMIT + 1]),
        413
    );
    let before = now_ms();
    assert_eq!(
        timings.report(None, &HeaderMap::new(), &report(json!({}))),
        204
    );
    let logs = collected(&listener).await;
    assert_eq!(logs.len(), 1);
    let log = &logs[0];
    // Five seconds before it was sent, by the clock of the service.
    let at: u64 = log["timeUnixNano"].as_str().unwrap().parse().unwrap();
    assert!((before - 5000..=now_ms() - 5000).contains(&(at / 1_000_000)));
    assert_eq!(log["eventName"], "network.http_completed");
    assert_eq!(field(log, "http.route"), "/v1/transcript");
    assert_eq!(field(log, "vela.key"), format!("{SPAN}.1"));
}

fn attribute(log: &Value, name: &str) -> Option<Value> {
    let all = log["attributes"].as_array().unwrap();
    all.iter()
        .any(|a| a["key"] == name)
        .then(|| field(log, name))
}

/// A forged report of the signed-in person. Its numbers stay, its words do not.
#[tokio::test]
async fn an_id_field_keeps_only_what_the_page_and_the_service_make() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let timings = Timings::start(socket, clock);
    let uuid = &SESSION[2..];
    let sha = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    let forged = [
        "10.1.2.3",
        "n-10.1.2.3",
        "fd7a::1",
        "report.pdf",
        "sk-live-4eC39HqLyjWDarjtT1zdp7dc",
        "c-sk-live-4eC39HqLyjWDarjtT1zdp7dc",
        "n-holiday-in-rome",
        "2130706433",
        &format!("meyer-{uuid}"),
        &format!("c-{uuid}-meyer"),
        &format!("c-{uuid}-"),
        &format!("n-{uuid}.pdf"),
    ]
    .map(str::to_owned);
    for id in &forged {
        let bad = report(json!({"session": id, "operation": id}));
        assert_eq!(timings.report(None, &HeaderMap::new(), &bad), 204, "{id}");
    }
    let sessions = [
        SESSION.to_owned(),
        format!("n-{TRACE}"),
        format!("n-auto-{TRACE}"),
        format!("n-tree-{TRACE}"),
        format!("n-c-{sha}"),
    ];
    for id in &sessions {
        let good = report(json!({ "session": id }));
        assert_eq!(timings.report(None, &HeaderMap::new(), &good), 204);
    }
    let operations = [
        uuid.to_owned(),
        format!("c-{uuid}"),
        format!("s-c-{uuid}"),
        format!("end-{sha}-2"),
        format!("paid-{sha}"),
        format!("agent-{uuid}"),
    ];
    for id in &operations {
        let good = report(json!({ "operation": id }));
        assert_eq!(timings.report(None, &HeaderMap::new(), &good), 204);
    }
    let logs = collected(&listener).await;
    let (bad, good) = logs.split_at(forged.len());
    for log in bad {
        assert_eq!(number(log, "duration_ms"), 40.0);
        assert_eq!(attribute(log, "matrix.session.id"), None, "{log}");
        assert_eq!(attribute(log, "matrix.operation.id"), None, "{log}");
    }
    let (first, second) = good.split_at(sessions.len());
    for (log, id) in first.iter().zip(&sessions) {
        assert_eq!(attribute(log, "matrix.session.id"), Some(json!(id)));
    }
    for (log, id) in second.iter().zip(&operations) {
        assert_eq!(attribute(log, "matrix.operation.id"), Some(json!(id)));
    }
}

#[tokio::test]
async fn the_build_of_a_page_is_the_one_of_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let timings = Timings::start(socket, clock);
    let own = String::from_utf8(report(json!({}))).unwrap();
    let forged = own.replace("0123456789ab", "10.1.2.3");
    for body in [own, forged] {
        assert_eq!(
            timings.report(None, &HeaderMap::new(), body.as_bytes()),
            204
        );
    }
    let logs = collected(&listener).await;
    assert_eq!(field(&logs[0], "build"), "0123456789ab");
    assert_eq!(field(&logs[1], "build"), "unknown");
}

/// The way of a report on a slow line, its body above all, is not in the rows.
#[tokio::test]
async fn a_slow_body_does_not_move_what_the_page_measured() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let timings = Timings::start(socket, clock);
    let told = timings.clone();
    let take = move |arrived: Option<axum::Extension<Arrived>>,
                     headers: HeaderMap,
                     body: axum::body::Bytes| {
        std::future::ready(told.report(arrived.map(|at| at.0), &headers, &body))
    };
    let app = timings.watch(Router::new().route(PATH, axum::routing::post(take)));
    let slow = futures_util::stream::once(async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        Ok::<_, std::io::Error>(report(json!({})))
    });
    let before = now_ms();
    let sent = Request::post(PATH).body(Body::from_stream(slow)).unwrap();
    assert_eq!(app.oneshot(sent).await.unwrap().status(), 204);
    let logs = collected(&listener).await;
    let at: u64 = logs[0]["timeUnixNano"].as_str().unwrap().parse().unwrap();
    let late = at / 1_000_000 - (before - 5000);
    assert!(late < 200, "{late} ms late");
}

#[tokio::test]
async fn an_account_and_a_free_method_are_not_in_the_records() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let inner = Router::new().route("/v1/commands", get(|| async { "text" }));
    let app = Router::new()
        .nest("/accounts/draven-work", inner)
        .route("/v1/account/draven-work", get(|| async { "text" }));
    let app = Timings::start(socket, clock).watch(app);
    let words = "PRIVATE-WORDS".repeat(1000);
    for (method, path) in [
        ("GET", "/accounts/draven-work/v1/commands"),
        ("GET", "/v1/account/draven-work"),
        (&*words, "/v1/account/draven-work"),
        ("GET", "/draven-work"),
    ] {
        let ask = Request::builder().method(method).uri(path);
        app.clone()
            .oneshot(ask.body(Body::empty()).unwrap())
            .await
            .unwrap();
    }
    let logs = collected(&listener).await;
    let seen: Vec<_> = logs
        .iter()
        .map(|l| (field(l, "http.request.method"), field(l, "http.route")))
        .map(|(a, b)| format!("{} {}", a.as_str().unwrap(), b.as_str().unwrap()))
        .collect();
    assert_eq!(
        seen,
        [
            "GET /accounts/{scope}/v1/commands",
            "GET /v1/account/{scope}",
            "other /v1/account/{scope}",
            "GET file",
        ]
    );
}

/// Without a collector the rows wait in memory, whoever sent them.
#[tokio::test]
async fn what_waits_has_a_limit_in_bytes_and_so_has_each_text() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let out = ship::start(socket.clone());
    let row = |text: &str| Row {
        service: "matrix-next",
        event: "http.server.request",
        at_ms: 1,
        trace: Some(text.into()),
        span: Some(text.into()),
        bad: false,
        attributes: (0..20)
            .map(|n| (format!("{n}{text}"), json!(text)))
            .collect(),
    };
    // Longer than any ID.
    out.put(row(&"y".repeat(100_000)));
    // Fewer than the queue has places.
    for _ in 0..2000 {
        out.put(row(&"x".repeat(150)));
    }
    tokio::task::yield_now().await;
    let listener = UnixListener::bind(&socket).unwrap();
    let mut size = 0;
    let mut lost = 0.0;
    while lost == 0.0 && size < 2000 {
        let logs = collected(&listener).await;
        for log in &logs {
            if log["eventName"] == "timings.lost" {
                lost = number(log, "records");
                continue;
            }
            size += 1;
            assert!(log.to_string().len() < 12_000, "{}", log.to_string().len());
        }
    }
    assert!(lost > 500.0, "{lost} of 2000 lost");
}

#[tokio::test]
async fn runtime_rows_join_by_trace_and_exclude_free_text() {
    use runtime::{Measurement, ResultCode, Stage};
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("collector");
    let listener = UnixListener::bind(&path).unwrap();
    let t = Timings::start(path, clock);
    t.runtime(Measurement {
        session: "n-example",
        operation: "private text /home/example",
        trace: TRACE,
        span: SPAN,
        stage: Stage::FirstOutput,
        code: ResultCode::Ok,
        at_ms: now_ms(),
        duration: Duration::from_millis(23),
    });
    let rows = tokio::time::timeout(Duration::from_secs(3), collected(&listener))
        .await
        .unwrap();
    let r = &rows[0];
    assert_eq!(r["eventName"], "cowboy.worker.first_output");
    assert_eq!(r["traceId"], TRACE);
    assert_eq!(number(r, "duration_ms"), 23.0);
    assert_eq!(field(r, "matrix.session.id"), "n-example");
    assert!(!r.to_string().contains("private"));
}

#[tokio::test]
async fn faults_and_smoothness_of_a_page_arrive_without_any_text() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let timings = Timings::start(socket, clock);
    let of = |event: Value| {
        json!({"page":SPAN,"sent":6000,"build":"0123456789ab","engine":"webkit","platform":"ios",
            "dropped":0,"events":[event]})
        .to_string()
        .into_bytes()
    };
    let fault = |code: &str| json!({"tag":"fault","n":1,"at":1,"trace":TRACE,"code":code,"level":"error","count":2});
    for bad in ["Cannot read title", "a/file.ts", "Secret"] {
        assert_eq!(
            timings.report(None, &HeaderMap::new(), &of(fault(bad))),
            422,
            "{bad}"
        );
    }
    assert_eq!(
        timings.report(None, &HeaderMap::new(), &of(fault("asset.script_failed"))),
        204
    );
    let smooth = json!({"tag":"smooth","n":2,"at":1,"trace":TRACE,"during":"scroll","ms":4000,
        "worst":180,"frames":230,"late":4,"input":90});
    assert_eq!(timings.report(None, &HeaderMap::new(), &of(smooth)), 204);
    let logs = collected(&listener).await;
    assert_eq!(logs[0]["eventName"], "page.fault");
    assert_eq!(logs[0]["severityNumber"], 17);
    assert_eq!(field(&logs[0], "code"), "asset.script_failed");
    assert_eq!(logs[1]["eventName"], "page.smooth");
    assert_eq!(number(&logs[1], "late_frames"), 4.0);
    // The sender reads the answer of the collector first.
    while timings.status()["arrived"] == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(timings.status()["arrived"], 2);
    assert_eq!(timings.status()["lost"], 0);
}

#[tokio::test]
async fn a_compressed_answer_tells_its_size_before_and_the_time_it_took() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let answer = || async {
        let took = Duration::from_millis(3);
        (axum::Extension(Packed { raw: 900, took }), "packed")
    };
    let app = Timings::start(socket, clock).watch(Router::new().route("/v1/x", get(answer)));
    let reply = app.oneshot(ask("/v1/x")).await.unwrap();
    axum::body::to_bytes(reply.into_body(), 10).await.unwrap();
    let logs = collected(&listener).await;
    assert_eq!(number(&logs[0], "raw_bytes"), 900.0);
    assert_eq!(number(&logs[0], "bytes"), 6.0);
    assert_eq!(number(&logs[0], "pack_ms"), 3.0);
}

#[tokio::test(start_paused = true)]
async fn the_service_samples_itself_once_a_minute() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let timings = Timings::start(socket, clock);
    timings.sample(|| vec![("ledger_bytes", 42)]);
    let logs = collected(&listener).await;
    assert_eq!(logs[0]["eventName"], "service.sample");
    assert_eq!(number(&logs[0], "ledger_bytes"), 42.0);
    for name in ["memory_bytes", "cpu_ms", "thread_late_ms"] {
        assert!(number(&logs[0], name) >= 0.0);
    }
}

#[tokio::test]
async fn a_packed_report_is_read_and_cannot_grow_past_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let timings = Timings::start(socket, clock);
    let gzip = |data: &[u8]| {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut out, data).unwrap();
        out.finish().unwrap()
    };
    let of = |name: &'static str| {
        HeaderMap::from_iter([(header::CONTENT_ENCODING, name.parse().unwrap())])
    };
    assert_eq!(
        timings.report(None, &of("gzip"), &gzip(&report(json!({})))),
        204
    );
    let bomb = gzip(&vec![b' '; 50 << 20]);
    assert!(bomb.len() < 65_536);
    assert_eq!(timings.report(None, &of("gzip"), &bomb), 413);
    assert_eq!(timings.report(None, &of("gzip"), b"plain"), 400);
    assert_eq!(timings.report(None, &of("br"), b"plain"), 415);
    assert_eq!(collected(&listener).await.len(), 1);
}

#[tokio::test]
async fn what_came_by_a_place_says_so_and_a_free_word_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("in.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let timings = Timings::start(socket, clock);
    let app = timings.watch(Router::new().route("/v1/me", get(|| async { "ok" })));
    for word in [Some("gz"), Some("A title"), None] {
        let mut request = ask("/v1/me");
        let mut headers = HeaderMap::new();
        if let Some(word) = word {
            request
                .headers_mut()
                .insert("matrix-place", word.parse().unwrap());
            headers.insert("matrix-place", word.parse().unwrap());
        }
        app.clone().oneshot(request).await.unwrap();
        assert_eq!(timings.report(None, &headers, &report(json!({}))), 204);
    }
    let mut logs = Vec::new();
    while logs.len() < 6 {
        logs.extend(collected(&listener).await);
    }
    for event in ["http.server.request", "network.http_completed"] {
        let ways: Vec<_> = logs
            .iter()
            .filter(|log| log["eventName"] == event)
            .map(|log| attribute(log, "way"))
            .collect();
        assert_eq!(ways, [Some(json!("gz")), None, None], "{event}");
    }
}
