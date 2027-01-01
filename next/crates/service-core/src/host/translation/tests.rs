//! A stand-in for the translator. No test reaches a model or another host.
use super::*;
use crate::join::Shelf;
use axum::http::{Request, StatusCode};
use futures_util::StreamExt;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

const DESTINATION: &str = "provider.invalid";
const ID: &str = "00112233445566778899aabbccddeeff";
const TEXT: &str = "# Plan\n\nKeep the old words.";

#[derive(Clone, Debug)]
struct Seen {
    line: String,
    owner: String,
    destination: String,
    body: serde_json::Value,
}
type Log = Arc<Mutex<Vec<Seen>>>;

struct Lab {
    _root: tempfile::TempDir,
    reading: Reading,
    seen: Log,
    _stop: Stop,
}

/// The service stops with this, and its ledger goes.
struct Stop(watch::Sender<bool>, #[allow(dead_code)] crate::join::Shelf);

fn reading(root: &std::path::Path) -> Result<(Reading, Stop)> {
    reading_with(root, populated()?)
}

fn populated() -> Result<Shelf> {
    let shelf = Shelf::new()?;
    for session in ["n-secret", "n-other", "n-owned"] {
        shelf.add(session, &json!([]), &json!([]))?;
    }
    // Everybody reads the sessions that agents started, one only its owner.
    shelf.run(
        "UPDATE service_sessions SET registration=CAST(json_set(CAST(registration AS TEXT),
           '$.owner',json('{\"Agent\":\"n-1\"}')) AS BLOB) WHERE session<>'n-owned';
         INSERT INTO message_pins SELECT 'n-pin-'||value,'n-secret',value,value,
           json_object('id','n-pin-'||value,'session','n-secret','first',value,'last',value,
             'digest',printf('%064d',0),'title','','created',0) FROM json_each('[1,2]');",
    )?;
    Ok(shelf)
}

fn listener(root: &std::path::Path) -> Result<tokio::net::UnixListener> {
    Ok(tokio::net::UnixListener::bind(root.join("socket"))?)
}

fn reading_with(root: &std::path::Path, shelf: Shelf) -> Result<(Reading, Stop)> {
    let settings = Settings {
        socket: root.join("socket"),
        destination: DESTINATION.into(),
    };
    let db = shelf.db();
    let (stop, stopped) = watch::channel(false);
    let client = Client::open(&settings, stopped)?;
    let reading = Reading {
        settings,
        service: "svc-fixture".into(),
        db,
        client,
        on: Arc::default(),
    };
    Ok((reading, Stop(stop, shelf)))
}
/// The stand-in answers every request with `reply`.
async fn lab(reply: impl Fn(&Seen) -> Response + Clone + Send + Sync + 'static) -> Result<Lab> {
    lab_with(populated()?, reply).await
}

async fn lab_with(
    shelf: Shelf,
    reply: impl Fn(&Seen) -> Response + Clone + Send + Sync + 'static,
) -> Result<Lab> {
    let root = tempfile::tempdir()?;
    let listener = listener(root.path())?;
    let (reading, stop) = reading_with(root.path(), shelf)?;
    let seen = Log::default();
    let log = seen.clone();
    let app = Router::new()
        .fallback(move |request: Request<Body>| {
            let (log, reply) = (log.clone(), reply.clone());
            async move {
                let (parts, body) = request.into_parts();
                let bytes = axum::body::to_bytes(body, 4 << 20).await.unwrap();
                let head = |name: &str| {
                    let value = parts.headers.get(name).map(|v| v.to_str().unwrap());
                    value.unwrap_or_default().to_owned()
                };
                let seen = Seen {
                    line: format!("{} {}", parts.method, parts.uri),
                    owner: head("x-torres-owner"),
                    destination: head("x-destination"),
                    body: serde_json::from_slice(&bytes).unwrap_or_default(),
                };
                log.lock().unwrap().push(seen.clone());
                reply(&seen)
            }
        })
        .layer(DefaultBodyLimit::disable());
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(Lab {
        _root: root,
        reading,
        seen,
        _stop: stop,
    })
}

impl Lab {
    fn turn(&self, owner: &str, enabled: bool) -> Result<()> {
        turn(&self.reading, owner, enabled)
    }
    fn lines(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter().map(|s| s.line.clone()).collect()
    }
    async fn ask(&self, who: &str, method: &str, path: &str, body: serde_json::Value) -> Response {
        ask(&self.reading, who, method, path, body).await
    }
    async fn open(&self, who: &str) -> Response {
        self.ask(who, "POST", "", sent(TEXT)).await
    }
    async fn listen(&self, who: &str) -> Response {
        let path = format!("/{ID}/events?reader=r-1");
        self.ask(who, "GET", &path, json!(null)).await
    }
}
fn turn(reading: &Reading, owner: &str, enabled: bool) -> Result<()> {
    let view = (reading.db).read_with(|tx| settings::view(tx, &reading.settings, owner))?;
    let q = ReaderWrite {
        dataset: view.dataset,
        operation: format!("turn-{}", view.revision),
        expected_revision: view.revision,
        values: Reader {
            enabled,
            ..view.values
        },
    };
    assert_eq!(reading.edit(owner, q, true)?.0, StatusCode::OK);
    Ok(())
}
async fn ask(
    reading: &Reading,
    who: &str,
    method: &str,
    path: &str,
    body: serde_json::Value,
) -> Response {
    let caller = Caller::Person {
        subject: who.into(),
    };
    let request = Request::builder()
        .method(method)
        .uri(format!("{DOCUMENTS}{path}"))
        .header("content-type", "application/json")
        // Nothing that a browser adds may reach the translator.
        .header("authorization", "Bearer browser")
        .header("x-torres-owner", "browser")
        .extension(caller)
        .body(Body::from(body.to_string()))
        .unwrap();
    router(reading.clone()).oneshot(request).await.unwrap()
}
fn sent(source: &str) -> serde_json::Value {
    json!({"library":"session:n-secret","path":"/home/somebody/plan.md","lineage":"reader",
        "revision":7,"source":source,"mode":"progressive","frontmatter":false,
        "focus":{"reader":"r-1","seq":1,"visible":[0],"nearby":[]}})
}
async fn text(answer: Response) -> String {
    let bytes = axum::body::to_bytes(answer.into_body(), 16 << 20).await;
    String::from_utf8(bytes.unwrap().to_vec()).unwrap()
}
fn opened(extra: serde_json::Value) -> Response {
    let mut reply = json!({"id":ID,"revision":0,"segmenterVersion":1,"degraded":null,"later":1,
        "units":[{"index":0,"kind":"heading","from":2,"to":6,"linePrefix":"","key":"a"},
                 {"index":1,"kind":"prose","from":8,"to":27,"linePrefix":"","key":"b"}],
        "states":[{"index":0,"generation":0,"status":"verified","translation":"计划"}]});
    for (key, value) in extra.as_object().unwrap() {
        reply[key] = value.clone();
    }
    Json(reply).into_response()
}
fn stream(body: impl Into<Body>) -> Response {
    ([("content-type", "text/event-stream")], body.into()).into_response()
}
/// Says this and then stays open without a word.
fn then_silent(first: &'static str) -> Response {
    let first = futures_util::stream::iter([Ok::<_, std::io::Error>(first)]);
    stream(Body::from_stream(
        first.chain(futures_util::stream::pending()),
    ))
}
const READY: &str = "event: ready\ndata: {\"revision\":1,\"degraded\":null}\n\n";
fn status(code: u16) -> Response {
    StatusCode::from_u16(code).unwrap().into_response()
}

#[tokio::test]
async fn a_document_is_opened_followed_steered_and_left() -> Result<()> {
    const STREAM: &str = concat!(
        "event: snapshot\ndata: {\"revision\":1,\"units\":[{\"index\":0,\"generation\":0,\"status\":\"verified\",\"translation\":\"计划\",\"extra\":1}]}\n\n",
        "event: ready\ndata: {\"revision\":1,\"degraded\":null}\n\n",
        ": keep-alive\n\n",
        "event: delta\ndata: {\"type\":\"delta\",\"revision\":2,\"index\":1,\"generation\":0,\"text\":\"保留\"}\n\n",
        "event: unit\ndata: {\"type\":\"unit\",\"revision\":3,\"unit\":{\"index\":1,\"generation\":0,\"status\":\"verified\",\"translation\":\"保留旧词。\"}}\n\n",
        "event: idle\ndata: {\"type\":\"idle\",\"revision\":4,\"complete\":true}\n\n",
    );
    let lab = lab(|seen| match seen.line.split(' ').next().unwrap() {
        "POST" if seen.line.ends_with("/v1/translations") => opened(json!({})),
        // One byte at a time, so that every event and letter is cut somewhere.
        "GET" => stream(Body::from_stream(futures_util::stream::iter(
            STREAM.bytes().map(|b| Ok::<_, std::io::Error>(vec![b])),
        ))),
        _ => status(204),
    })
    .await?;
    lab.turn("somebody@example.test", true)?;
    let answer = lab.open("somebody@example.test").await;
    assert_eq!(answer.status(), 200);
    assert_eq!(answer.headers()["cache-control"], "no-store");
    let body: serde_json::Value = serde_json::from_str(&text(answer).await)?;
    assert_eq!((&body["id"], &body["later"]), (&json!(ID), &json!(null)));
    assert_eq!(body["units"][1]["linePrefix"], "");
    let answer = lab.listen("somebody@example.test").await;
    assert_eq!(answer.headers()["content-type"], "text/event-stream");
    assert_eq!(text(answer).await, STREAM.replace(",\"extra\":1", ""));
    for (method, path, body) in [
        (
            "PUT",
            "/focus",
            json!({"reader":"r-1","seq":2,"visible":[1],"nearby":[0]}),
        ),
        ("POST", "/retranslate", json!({"units":[1]})),
        ("DELETE", "?reader=r-1", json!(null)),
    ] {
        let path = format!("/{ID}{path}");
        let answer = lab
            .ask("somebody@example.test", method, &path, body.clone())
            .await;
        assert_eq!(answer.status(), 204, "{path}");
        let last = lab.seen.lock().unwrap().last().unwrap().clone();
        assert_eq!(last.line, format!("{method} /v1/translations{path}"));
        assert_eq!(last.body, body);
    }

    let seen = lab.seen.lock().unwrap().clone();
    assert_eq!(seen[0].body["source"], TEXT);
    assert_eq!(seen[0].body["frontmatter"], false);
    let owner = seen[0].owner.clone();
    assert!(owner.len() == 64 && seen.iter().all(|s| s.owner == owner));
    assert!(seen.iter().all(|s| s.destination == DESTINATION));
    let all = format!("{seen:?}");
    for name in ["somebody", "n-secret", "plan.md", "browser", "svc-fixture"] {
        assert!(!all.contains(name), "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn persons_are_apart_and_nothing_leaves_for_one_who_has_it_off() -> Result<()> {
    let lab = lab(|_| opened(json!({}))).await?;
    lab.turn("a", true)?;
    lab.turn("b", true)?;
    for who in ["a", "b", "a"] {
        assert_eq!(lab.open(who).await.status(), 200);
    }
    let owners: Vec<_> = (lab.seen.lock().unwrap().drain(..))
        .map(|s| s.owner)
        .collect();
    assert!(owners[0] != owners[1] && owners[0] == owners[2]);

    lab.turn("a", false)?;
    for who in ["a", "never"] {
        assert_eq!(lab.open(who).await.status(), 409);
        assert_eq!(lab.listen(who).await.status(), 409);
        let again = format!("/{ID}/retranslate");
        let answer = lab.ask(who, "POST", &again, json!({"units":[0]})).await;
        assert_eq!(answer.status(), 409);
    }
    assert!(lab.lines().is_empty());
    // Leaving still works, or the work there would go on.
    let leave = format!("/{ID}?reader=r-1");
    lab.ask("a", "DELETE", &leave, json!(null)).await;
    assert_eq!(lab.lines().len(), 1);
    assert_eq!(lab.open("b").await.status(), 200);

    let agent = Request::post(DOCUMENTS)
        .extension(Caller::AgentSession {
            session: "n-1".into(),
        })
        .body(Body::from(sent(TEXT).to_string()))?;
    let answer = router(lab.reading.clone()).oneshot(agent).await?;
    assert_eq!(answer.status(), 403);
    Ok(())
}

#[tokio::test]
async fn a_saved_choice_never_sends_a_document_to_a_different_destination() -> Result<()> {
    let original = lab(|_| opened(json!({}))).await?;
    let mut other = lab(|_| opened(json!({}))).await?;
    original.turn("a", true)?;
    let first = text(original.open("a").await).await;
    assert!(first.contains("计划"));

    // Reuse the same service ledger with a fresh in-memory settings cache.
    // A changed destination must not inherit the original opt-in.
    other.reading.db = original.reading.db.clone();
    other.reading.settings.destination = "elsewhere.invalid".into();
    assert_eq!(other.open("a").await.status(), 409);
    assert!(other.lines().is_empty());

    let mut back = original.reading.clone();
    back.on = Arc::default();
    let again = ask(&back, "a", "POST", "", sent(TEXT)).await;
    assert_eq!(text(again).await, first);
    let seen = original.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].owner, seen[1].owner);
    assert_eq!(seen[0].body["library"], seen[1].body["library"]);
    assert_eq!(seen[0].body["path"], seen[1].body["path"]);
    Ok(())
}

#[tokio::test]
async fn every_refusal_there_is_one_the_page_understands() -> Result<()> {
    let seed = populated()?.close();
    for (there, here) in [
        (400, 422),
        (403, 409),
        (404, 404),
        (408, 429),
        (413, 413),
        (429, 429),
        (500, 503),
        (503, 503),
    ] {
        let lab = lab_with(Shelf::copy_from(&seed)?, move |_| status(there)).await?;
        lab.turn("a", true)?;
        for answer in [lab.open("a").await, lab.listen("a").await] {
            assert_eq!(answer.status(), here, "{there}");
            assert_eq!(text(answer).await, "");
        }
        assert_eq!(lab.lines().len(), 2, "nothing is repeated by itself");
    }
    for reason in ["budget", "quota", "something new"] {
        let lab = lab_with(Shelf::copy_from(&seed)?, move |_| {
            opened(json!({"degraded":reason}))
        })
        .await?;
        lab.turn("a", true)?;
        let body: serde_json::Value = serde_json::from_str(&text(lab.open("a").await).await)?;
        let known = if reason == "something new" {
            "unavailable"
        } else {
            reason
        };
        assert_eq!(body["degraded"], known);
    }
    Ok(())
}

#[tokio::test]
async fn a_redirect_is_not_followed() -> Result<()> {
    let lab = lab(|_| {
        let other = [("location", "http://elsewhere.invalid/v1/translations")];
        (StatusCode::TEMPORARY_REDIRECT, other).into_response()
    })
    .await?;
    lab.turn("a", true)?;
    assert_eq!(lab.open("a").await.status(), 502);
    assert_eq!(lab.listen("a").await.status(), 502);
    assert_eq!(lab.lines().len(), 2);
    Ok(())
}

#[tokio::test]
async fn broken_and_huge_answers_go_no_further() -> Result<()> {
    let seed = populated()?.close();
    let unit = |from: usize, to: usize| json!([{"index":0,"kind":"prose","from":from,"to":to,"linePrefix":"","key":"a"}]);
    for extra in [
        json!({"id":"../x"}),
        json!({"units":unit(0, 28)}),
        json!({"units":unit(9, 3), "states":[]}),
        json!({"units":[], "states":[{"index":0,"generation":0,"status":"waiting"}]}),
        json!({"units":"many"}),
        json!({"later":"x".repeat(9 << 20)}),
    ] {
        let lab = lab_with(Shelf::copy_from(&seed)?, move |_| opened(extra.clone())).await?;
        lab.turn("a", true)?;
        assert_eq!(lab.open("a").await.status(), 502);
    }
    let huge = format!(
        "event: delta\ndata: {{\"type\":\"delta\",\"text\":\"{}\"",
        "x".repeat(3 << 20)
    );
    for wrong in [
        "event: ready\ndata: {\"revision\":\n\n".into(),
        "event: unit\ndata: {\"type\":\"unit\",\"revision\":1}\n\n".into(),
        "event: unit\ndata: {\"type\":\"unit\",\"revision\":1,\"unit\":{\"index\":0,\"generation\":0,\"status\":\"verified\",\"translation\":[]}}\n\n".into(),
        "event: script\ndata: {}\n\n".into(),
        "no event\n\n".into(),
        huge,
    ] {
        let lab = lab_with(Shelf::copy_from(&seed)?, move |_| stream(format!("{READY}{wrong}{READY}"))).await?;
        lab.turn("a", true)?;
        let answer = lab.listen("a").await;
        assert_eq!(answer.status(), 200);
        assert_eq!(text(answer).await, READY, "nothing after the fault");
    }
    let lab = lab_with(Shelf::copy_from(&seed)?, |_| READY.into_response()).await?;
    lab.turn("a", true)?;
    assert_eq!(lab.listen("a").await.status(), 502, "no event stream");
    Ok(())
}

#[tokio::test]
async fn a_stream_that_is_cut_or_silent_only_ends() -> Result<()> {
    let cut = lab(|_| {
        stream(Body::from_stream(futures_util::stream::unfold(
            0,
            |n| async move {
                if n == 1 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    return Some((Err(std::io::Error::other("cut")), 2));
                }
                Some((Ok(format!("{READY}event: unit\ndata: {{\"ty")), 1))
            },
        )))
    })
    .await?;
    cut.turn("a", true)?;
    // The unfinished event is not passed on.
    assert_eq!(text(cut.listen("a").await).await, READY);
    assert_eq!(cut.reading.client.streams_left(), 8);

    let silent = lab(|_| then_silent(READY)).await?;
    silent.turn("a", true)?;
    let answer = silent.listen("a").await;
    assert_eq!(silent.reading.client.streams_left(), 7);
    tokio::time::pause();
    let begun = tokio::time::Instant::now();
    assert_eq!(text(answer).await, READY);
    assert!(begun.elapsed() >= Duration::from_secs(34) && begun.elapsed().as_secs() < 60);
    assert_eq!(silent.reading.client.streams_left(), 8);
    Ok(())
}

/// Something every 15 seconds, as the translator does.
fn beating() -> Response {
    let beats = futures_util::stream::unfold(0, |n| async move {
        if n > 0 {
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
        Some((Ok::<_, std::io::Error>(": keep-alive\n\n"), n + 1))
    });
    stream(Body::from_stream(beats))
}

#[tokio::test]
async fn a_stream_ends_when_translation_is_turned_off_and_by_its_age() -> Result<()> {
    let lab = lab(|_| beating()).await?;
    lab.turn("a", true)?;
    lab.turn("b", true)?;
    let (a, b) = (lab.listen("a").await, lab.listen("b").await);
    tokio::time::pause();
    let begun = tokio::time::Instant::now();
    lab.turn("a", false)?;
    text(a).await;
    assert!(begun.elapsed().as_secs() <= 16, "{:?}", begun.elapsed());
    text(b).await;
    let age = begun.elapsed().as_secs();
    assert!((880..=920).contains(&age), "{age}");
    Ok(())
}

#[tokio::test]
async fn a_page_that_goes_or_takes_nothing_gives_its_place_back() -> Result<()> {
    let lab = lab(|_| {
        let many = futures_util::stream::repeat_with(|| Ok::<_, std::io::Error>(READY));
        stream(Body::from_stream(many))
    })
    .await?;
    lab.turn("a", true)?;
    drop(lab.listen("a").await);
    let answer = lab.listen("a").await;
    tokio::time::pause();
    // Nobody reads this answer.
    tokio::time::sleep(Duration::from_secs(50)).await;
    assert_eq!(lab.reading.client.streams_left(), 8);
    drop(answer);
    Ok(())
}

#[tokio::test]
async fn one_that_never_answers_costs_a_moment_and_no_queue() -> Result<()> {
    let root = tempfile::tempdir()?;
    let _listener = listener(root.path())?;
    let (reading, stop) = reading(root.path())?;
    turn(&reading, "a", true)?;
    let (first, rest) = tokio::join!(
        async {
            tokio::join!(
                ask(&reading, "a", "POST", "", sent(TEXT)),
                ask(&reading, "a", "POST", "", sent(TEXT))
            )
        },
        async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            // Both places are taken. This one does not wait for them.
            let begun = std::time::Instant::now();
            let refused = ask(&reading, "a", "POST", "", sent(TEXT)).await.status();
            // Nor does the ledger wait for the translator.
            reading.db.write_with(|_| Ok(()))?;
            assert!(begun.elapsed() < Duration::from_millis(500));
            tokio::time::pause();
            Ok::<_, anyhow::Error>(refused)
        }
    );
    assert_eq!(rest?, 429);
    assert_eq!(
        (first.0.status(), first.1.status()),
        (503.try_into()?, 503.try_into()?)
    );

    // A restart of the service does not wait for it either.
    tokio::time::resume();
    let begun = std::time::Instant::now();
    let (answer, ()) = tokio::join!(ask(&reading, "a", "POST", "", sent(TEXT)), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        stop.0.send_replace(true);
    });
    assert_eq!(answer.status(), 503);
    assert!(begun.elapsed() < Duration::from_secs(5));
    Ok(())
}

#[tokio::test]
async fn an_answer_cut_in_the_middle_is_none() -> Result<()> {
    let root = tempfile::tempdir()?;
    let listener = listener(root.path())?;
    let (reading, _stop) = reading(root.path())?;
    turn(&reading, "a", true)?;
    let (answer, served) = tokio::join!(ask(&reading, "a", "POST", "", sent(TEXT)), async {
        let (mut socket, _) = listener.accept().await?;
        ensure_read(&mut socket).await?;
        socket
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 900\r\n\r\n{\"id\":")
            .await?;
        Ok::<_, anyhow::Error>(())
    });
    served?;
    assert_eq!(answer.status(), 503);
    drop(listener);
    // Nobody listens any more.
    let gone = ask(&reading, "a", "POST", "", sent(TEXT)).await;
    assert_eq!(gone.status(), 503);
    Ok(())
}
async fn ensure_read(socket: &mut tokio::net::UnixStream) -> Result<()> {
    let mut all = Vec::new();
    while !all.ends_with(b"}") {
        let mut part = [0; 4096];
        let n = socket.read(&mut part).await?;
        anyhow::ensure!(n > 0, "no request");
        all.extend_from_slice(&part[..n]);
    }
    Ok(())
}

#[tokio::test]
async fn lasting_failures_start_a_pause_that_ends() -> Result<()> {
    let broken = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let now = broken.clone();
    let lab = lab(move |_| {
        if now.load(std::sync::atomic::Ordering::Relaxed) {
            status(500)
        } else {
            opened(json!({}))
        }
    })
    .await?;
    lab.turn("a", true)?;
    tokio::time::pause();
    // The page asks again after growing pauses.
    let mut asked = 0;
    let begun = tokio::time::Instant::now();
    while lab.open("a").await.status() != 409 {
        asked += 1;
        assert!(asked < 20);
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    assert!(asked >= 5 && begun.elapsed() >= Duration::from_secs(20));
    // During the pause nobody asks there, except to leave.
    assert_eq!(lab.lines().len(), asked);
    assert_eq!(lab.listen("a").await.status(), 409);
    assert_eq!(lab.lines().len(), asked);
    broken.store(false, std::sync::atomic::Ordering::Relaxed);
    let leave = format!("/{ID}?reader=r-1");
    assert_eq!(
        lab.ask("a", "DELETE", &leave, json!(null)).await.status(),
        204
    );
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(lab.open("a").await.status(), 200);
    Ok(())
}

#[tokio::test]
async fn a_short_restart_there_starts_no_pause() -> Result<()> {
    let lab = lab(|_| status(503)).await?;
    lab.turn("a", true)?;
    tokio::time::pause();
    for _ in 0..12 {
        assert_eq!(lab.open("a").await.status(), 503);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Ok(())
}

#[tokio::test]
async fn wrong_requests_stay_here() -> Result<()> {
    let lab = lab(|_| status(204)).await?;
    lab.turn("a", true)?;
    let mut prefetch = sent(TEXT);
    prefetch["mode"] = json!("prefetch");
    let mut named = sent(TEXT);
    named["address"] = json!("http://elsewhere");
    let mut reader = sent(TEXT);
    reader["focus"]["reader"] = json!("a&b");
    for (body, code) in [
        (prefetch, 422),
        (named, 422),
        (reader, 422),
        (json!([]), 422),
        (sent(&"ä".repeat(600_000)), 413),
    ] {
        assert_eq!(lab.ask("a", "POST", "", body).await.status(), code);
    }
    for (method, path) in [
        ("GET", "/..%2Fusage/events?reader=r".to_owned()),
        ("GET", format!("/{ID}/events?reader=a%26b")),
        ("DELETE", format!("/{ID}?reader=")),
        ("DELETE", format!("/{}?reader=r", ID.to_uppercase())),
    ] {
        let code = lab.ask("a", method, &path, json!(null)).await.status();
        assert!(code == 404 || code == 422, "{path} {code}");
    }
    assert!(lab.lines().is_empty());
    Ok(())
}

#[test]
fn only_a_socket_and_a_plain_host_are_usable() {
    let check = |socket: &str, destination: &str| {
        let settings = Settings {
            socket: socket.into(),
            destination: destination.into(),
        };
        client::check(&settings).is_ok()
    };
    assert!(check("/run/translator.sock", "api.example.invalid"));
    assert!(check("/run/translator.sock", "127.0.0.1:8799"));
    for socket in ["", "translator.sock", &format!("/{}", "x".repeat(107))] {
        assert!(!check(socket, "api.example.invalid"), "{socket}");
    }
    for host in [
        "",
        ".",
        "https://api.example.invalid",
        "a/b",
        "a b",
        "a@b",
        "API",
    ] {
        assert!(!check("/run/translator.sock", host), "{host}");
    }
}

#[tokio::test]
async fn the_spending_is_shown_as_the_translator_says_it() -> Result<()> {
    let said = json!({"destination":DESTINATION,"model_name":"model-1","stopped":"budget",
        "day_micros":20_000,"day_limit_micros":500_000,"month_micros":70_000,
        "month_limit_micros":3_000_000});
    let sent = said.clone();
    let lab = lab(move |seen| {
        assert_eq!(seen.line, "GET /v1/usage");
        Json(sent.clone()).into_response()
    })
    .await?;
    let asked = async |lab: &Lab, caller| {
        let request = Request::get("/v1/translation/usage").extension(caller);
        let request = request.body(Body::empty()).unwrap();
        router(lab.reading.clone()).oneshot(request).await.unwrap()
    };
    // Also before a person turns translation on, to decide about it.
    let person = Caller::Person {
        subject: "a".into(),
    };
    let answer = asked(&lab, person.clone()).await;
    assert_eq!(answer.status(), 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text(answer).await)?,
        said
    );
    let agent = Caller::AgentSession {
        session: "n-1".into(),
    };
    assert_eq!(asked(&lab, agent).await.status(), 403);
    let broken = lab_with(populated()?, |_| Json(json!({"spent":1})).into_response()).await?;
    assert_eq!(asked(&broken, person).await.status(), 502);
    Ok(())
}

#[test]
fn turning_on_needs_the_issuer_and_changes_happen_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let (reading, _stop) = reading(root.path())?;
    let view = |r: &Reading, who: &str| r.db.read_with(|tx| settings::view(tx, &r.settings, who));
    let first = view(&reading, "a")?;
    assert!(!first.values.enabled && first.revision == 0);
    let q = |operation: &str, revision, enabled| ReaderWrite {
        dataset: first.dataset.clone(),
        operation: operation.into(),
        expected_revision: revision,
        values: Reader {
            enabled,
            default_mode: "en".into(),
        },
    };
    let code = |who: &str, q, recent| reading.edit(who, q, recent).map(|(code, _)| code.as_u16());
    assert_eq!(code("a", q("on", 0, true), false)?, 428);
    assert_eq!(code("b", q("on", 0, true), true)?, 422);
    assert_eq!(code("a", q("on", 0, true), true)?, 200);
    assert_eq!(reading.known("a"), Some(true));
    assert_eq!(code("a", q("on", 0, true), true)?, 200);
    assert_eq!(code("a", q("on", 0, false), true)?, 409);
    assert_eq!(code("a", q("off", 0, false), true)?, 409);
    assert_eq!(view(&reading, "a")?.revision, 1);
    assert_eq!(code("a", q("off", 1, false), false)?, 200);
    assert_eq!(reading.known("a"), Some(false));
    // Nobody has agreed to another destination yet.
    turn(&reading, "a", true)?;
    let mut moved = reading.clone();
    moved.settings.destination = "elsewhere.invalid".into();
    assert!(!view(&moved, "a")?.values.enabled);
    assert!(view(&reading, "a")?.values.enabled);
    Ok(())
}

fn delete(reading: &Reading, session: &str) -> Result<()> {
    reading.db.write_with(|tx| {
        tx.execute("DELETE FROM service_sessions WHERE session=?", [session])?;
        forget_session(tx, session)
    })
}
fn open_erases(reading: &Reading) -> Result<u64> {
    let sql = "SELECT count(*) FROM reader_sent WHERE session IS NULL AND erased IS NULL";
    (reading.db).read_with(|tx| Ok(tx.query_row(sql, [], |r| r.get(0))?))
}

#[tokio::test]
async fn one_library_is_one_document_and_nothing_else_is_sent() -> Result<()> {
    let lab = lab(|_| opened(json!({}))).await?;
    lab.turn("a", true)?;
    let mut sent_as = Vec::new();
    for (library, path) in [
        ("session:n-secret", "a.md"),
        ("session:n-secret", "b.md"),
        ("doc:n-pin-1", "a.md"),
        ("doc:n-pin-2", "a.md"),
        ("session:n-other", "a.md"),
    ] {
        let mut document = sent(TEXT);
        document["library"] = json!(library);
        document["path"] = json!(path);
        assert_eq!(lab.ask("a", "POST", "", document).await.status(), 200);
        let body = lab.seen.lock().unwrap().pop().unwrap().body;
        sent_as.push((body["library"].clone(), body["path"].clone()));
    }
    let libraries: std::collections::HashSet<_> = sent_as.iter().map(|s| s.0.to_string()).collect();
    assert_eq!(libraries.len(), 5);
    // Whatever path the page gives a pin, one erase finds it.
    let mut document = sent(TEXT);
    document["library"] = json!("doc:n-pin-1");
    document["path"] = json!("b.md");
    assert_eq!(lab.ask("a", "POST", "", document).await.status(), 200);
    let body = lab.seen.lock().unwrap().pop().unwrap().body;
    assert_eq!(body["library"], sent_as[2].0);
    for library in [
        "session:none",
        "doc:n-pin-9",
        "draft:1",
        "n-secret",
        "session:",
    ] {
        let mut document = sent(TEXT);
        document["library"] = json!(library);
        assert_eq!(lab.ask("a", "POST", "", document).await.status(), 422);
    }
    delete(&lab.reading, "n-secret")?;
    assert_eq!(lab.open("a").await.status(), 422, "a late one is refused");
    assert!(lab.lines().is_empty());
    Ok(())
}

#[tokio::test]
async fn an_erase_is_repeated_until_it_is_done_also_after_a_restart() -> Result<()> {
    let answer = Arc::new(std::sync::atomic::AtomicU16::new(404));
    let now = answer.clone();
    let lab = lab(move |seen| {
        if seen.line.starts_with("DELETE /v1/documents") {
            status(now.load(std::sync::atomic::Ordering::Relaxed))
        } else {
            opened(json!({}))
        }
    })
    .await?;
    for who in ["a", "b"] {
        lab.turn(who, true)?;
        assert_eq!(lab.open(who).await.status(), 200);
    }
    let sent: Vec<_> = lab.seen.lock().unwrap().drain(..).collect();
    let wanted = |n: usize| {
        let library = sent[n].body["library"].as_str().unwrap();
        (
            format!("DELETE /v1/documents?library={library}"),
            sent[n].owner.clone(),
        )
    };
    let asked = || -> Vec<_> {
        let seen = lab.seen.lock().unwrap();
        seen.iter()
            .map(|s| (s.line.clone(), s.owner.clone()))
            .collect()
    };
    // Turned off again: what was sent must go all the same.
    lab.turn("a", false)?;
    tokio::time::pause();
    let (stop, stopped) = watch::channel(false);
    let first = tokio::spawn(lab.reading.clone().erase_all(stopped));
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(asked().is_empty(), "no session is deleted");

    delete(&lab.reading, "n-secret")?;
    assert_eq!(open_erases(&lab.reading)?, 2);
    tokio::time::sleep(Duration::from_secs(50)).await;
    assert!(asked().is_empty(), "a submission could still be under way");
    // Any answer but 204 is none, and the pauses grow.
    for code in [404, 200, 401, 500, 503, 307] {
        answer.store(code, std::sync::atomic::Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(1200)).await;
        assert_eq!(open_erases(&lab.reading)?, 2, "{code}");
    }
    let tried = asked();
    assert!((6..=12).contains(&tried.len()), "{}", tried.len());
    assert!(tried.contains(&wanted(0)) && tried.contains(&wanted(1)));
    stop.send_replace(true);
    first.await?;

    lab.seen.lock().unwrap().clear();
    answer.store(204, std::sync::atomic::Ordering::Relaxed);
    // Without its socket nothing is erased, and the note stays.
    let mut moved = lab.reading.clone();
    moved.settings.socket = "/nonexistent/socket".into();
    let (_other, stopped) = watch::channel(false);
    moved.client = Client::open(&moved.settings, stopped.clone())?;
    let other = tokio::spawn(moved.erase_all(stopped));
    tokio::time::sleep(Duration::from_secs(200)).await;
    assert!(asked().is_empty() && open_erases(&lab.reading)? == 2);
    other.abort();

    let (_stop, stopped) = watch::channel(false);
    tokio::spawn(lab.reading.clone().erase_all(stopped));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(open_erases(&lab.reading)?, 0);
    assert_eq!(asked(), [wanted(0), wanted(1)], "at once, and each once");
    let kept = || -> Result<u64> {
        let sql = "SELECT count(*) FROM reader_sent WHERE session IS NULL";
        (lab.reading.db).read_with(|tx| Ok(tx.query_row(sql, [], |r| r.get(0))?))
    };
    // The translator's disk can come back from a copy, so they go out again.
    tokio::time::sleep(Duration::from_secs(86_500)).await;
    assert_eq!((asked().len(), kept()?), (4, 2));
    lab.reading
        .db
        .write_with(|tx| Ok(tx.execute("UPDATE reader_sent SET erased=erased-8*86400000", [])?))?;
    // After a week they end, but only with one that is done.
    answer.store(503, std::sync::atomic::Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(2 * 86_400)).await;
    assert_eq!(kept()?, 2);
    answer.store(204, std::sync::atomic::Ordering::Relaxed);
    tokio::time::sleep(Duration::from_secs(7200)).await;
    assert_eq!(kept()?, 0);
    Ok(())
}

/// The page deletes a pinned document. Only that one is erased there, for every
/// person who read it. The session, its files and its other pins stay.
#[tokio::test]
async fn a_deleted_pin_is_erased_there_and_nothing_beside_it() -> Result<()> {
    let lab = lab(|seen| {
        if seen.line.starts_with("DELETE ") {
            status(204)
        } else {
            opened(json!({}))
        }
    })
    .await?;
    lab.turn("a", true)?;
    lab.turn("b", true)?;
    let mut wanted = Vec::new();
    for (who, library) in [
        ("a", "doc:n-pin-1"),
        ("b", "doc:n-pin-1"),
        ("a", "doc:n-pin-2"),
        ("a", "session:n-secret"),
        ("a", "session:n-other"),
    ] {
        let mut document = sent(TEXT);
        document["library"] = json!(library);
        assert_eq!(lab.ask(who, "POST", "", document).await.status(), 200);
        let seen = lab.seen.lock().unwrap().pop().unwrap();
        let name = seen.body["library"].as_str().unwrap().to_owned();
        wanted.push((format!("DELETE /v1/documents?library={name}"), seen.owner));
    }
    let request = Request::post("/v1/pins/remove")
        .header("content-type", "application/json")
        .extension(Caller::Person {
            subject: "a".into(),
        })
        .body(Body::from(json!({"id":"n-pin-1"}).to_string()))?;
    let pins = lab._stop.1.service().pin_routes(true);
    assert_eq!(pins.oneshot(request).await?.status(), 200);
    assert_eq!(open_erases(&lab.reading)?, 2);
    let mut late = sent(TEXT);
    late["library"] = json!("doc:n-pin-1");
    assert_eq!(lab.ask("a", "POST", "", late).await.status(), 422);

    let asked = || -> std::collections::BTreeSet<_> {
        let mut seen = lab.seen.lock().unwrap();
        seen.drain(..).map(|s| (s.line, s.owner)).collect()
    };
    tokio::time::pause();
    let (_stop, stopped) = watch::channel(false);
    tokio::spawn(lab.reading.clone().erase_all(stopped));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(asked(), wanted[..2].iter().cloned().collect());
    // The rest goes with the session, the other session stays.
    delete(&lab.reading, "n-secret")?;
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert_eq!(asked(), wanted[2..4].iter().cloned().collect());
    Ok(())
}

#[test]
fn a_fault_in_the_settings_is_named_without_its_content() {
    let good = json!({"socket":"/run/s","destination":"api.example.invalid"});
    assert!(Settings::read(&good).is_ok());
    let said = |raw: &serde_json::Value| Settings::read(raw).err().unwrap().to_string();
    for (field, value, why) in [
        (
            "socket",
            json!(null),
            "settings_translation.socket is missing",
        ),
        (
            "destination",
            json!(["hush"]),
            "settings_translation.destination is no text",
        ),
        ("socket", json!("hush"), "invalid translator socket"),
        (
            "destination",
            json!("http://hush"),
            "invalid translator destination",
        ),
        (
            "hush",
            json!(1),
            "settings_translation has an unknown field",
        ),
    ] {
        let mut bad = good.clone();
        bad[field] = value;
        assert_eq!(said(&bad), why);
    }
    assert_eq!(said(&json!("hush")), "settings_translation is no object");
}

/// As the translator answers: 204 also when nothing is there, the streams of the
/// library break off, and its IDs are unknown from then on.
#[tokio::test]
async fn an_erase_ends_the_open_reader_and_nothing_comes_back() -> Result<()> {
    let (gone, erased) = watch::channel(false);
    let gone = Arc::new(gone);
    let lab = lab(move |seen| {
        let mut erased = erased.clone();
        let over = *erased.borrow();
        match seen.line.split_once(' ').unwrap() {
            ("DELETE", path) => match path.strip_prefix("/v1/documents?library=") {
                Some(name) if !name.is_empty() && name.len() <= 500 => {
                    gone.send_replace(true);
                    status(204)
                }
                _ => status(400),
            },
            ("GET", _) if over => status(404),
            ("GET", _) => {
                let first = futures_util::stream::iter([Ok(READY)]);
                let end = futures_util::stream::once(async move {
                    let _ = erased.wait_for(|gone| *gone).await;
                    Err(std::io::Error::other("erased"))
                });
                stream(Body::from_stream(first.chain(end)))
            }
            _ => opened(json!({})),
        }
    })
    .await?;
    lab.turn("a", true)?;
    assert_eq!(lab.open("a").await.status(), 200);
    let reader = lab.listen("a").await;
    delete(&lab.reading, "n-secret")?;
    let (_stop, stopped) = watch::channel(false);
    tokio::spawn(lab.reading.clone().erase_all(stopped));
    assert_eq!(text(reader).await, READY);
    // What the page does next: it asks for the stream, then sends the text again.
    assert_eq!(lab.listen("a").await.status(), 404);
    assert_eq!(lab.open("a").await.status(), 422);
    // The note of it goes after the answer from there.
    tokio::time::timeout(Duration::from_secs(10), async {
        while open_erases(&lab.reading)? > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    let sent = lab.lines().iter().filter(|l| l.starts_with("POST")).count();
    assert_eq!(sent, 1);
    Ok(())
}

#[tokio::test]
async fn a_busy_translator_pauses_nobody() -> Result<()> {
    let lab = lab(|_| status(429)).await?;
    lab.turn("a", true)?;
    tokio::time::pause();
    // The page asks again for as long as it is open.
    for _ in 0..30 {
        assert_eq!(lab.open("a").await.status(), 429);
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    Ok(())
}

/// Nothing bounds the notes, and a deletion holds the ledger while it looks.
#[tokio::test]
async fn a_deletion_finds_its_notes_by_an_index_also_in_an_older_ledger() -> Result<()> {
    let lab = lab(|_| status(204)).await?;
    let db = &lab.reading.db;
    db.write_with(|tx| {
        let old = "INSERT INTO reader_sent(person,library,place,session,pin)
            VALUES('p','l','here','n-other','n-pin-9')";
        Ok(tx.execute(old, [])?)
    })?;
    settings::prepare(db)?;
    settings::prepare(db)?;
    for column in ["session", "pin"] {
        let plan = format!(
            "EXPLAIN QUERY PLAN UPDATE reader_sent SET session=NULL,pin=NULL WHERE {column}='x'"
        );
        let plan: String = db.write_with(|tx| Ok(tx.query_row(&plan, [], |r| r.get(3))?))?;
        assert!(plan.contains(&format!("reader_sent_{column}")), "{plan}");
    }
    db.write_with(|tx| erase::forget_pin(tx, "n-pin-9"))?;
    assert_eq!(open_erases(&lab.reading)?, 1);
    Ok(())
}

/// For a dataset that is none: the ledger works, and nothing changes.
fn off() -> ReaderWrite {
    ReaderWrite {
        dataset: String::new(),
        operation: "o".into(),
        expected_revision: 1,
        values: Reader {
            enabled: false,
            default_mode: "en".into(),
        },
    }
}

/// Keeps the ledger busy until the sender goes.
fn busy(reading: &Reading) -> std::sync::mpsc::Sender<()> {
    let (db, (free, held)) = (reading.db.clone(), std::sync::mpsc::channel());
    let (began, begins) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        db.write_with(|_| {
            began.send(())?;
            // Ends also without the test, which would hang otherwise.
            let _ = held.recv_timeout(Duration::from_secs(3));
            Ok(())
        })
    });
    begins.recv().unwrap();
    free
}

/// The service has one network thread, as this test has.
#[tokio::test]
async fn a_change_that_waits_for_the_ledger_holds_nobody_else_up() -> Result<()> {
    let lab = lab(|_| status(204)).await?;
    lab.turn("a", true)?;
    lab.turn("b", true)?;
    let free = busy(&lab.reading);
    let reading = lab.reading.clone();
    let begun = std::time::Instant::now();
    let change = tokio::task::spawn_blocking(move || reading.edit("a", off(), true));
    // And one who asks the ledger for the first time.
    let reading = lab.reading.clone();
    let first = tokio::spawn(async move { reading.admit("c").await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let path = format!("/{ID}/focus");
    let focus = json!({"reader": "r-1", "seq": 2, "visible": [0], "nearby": []});
    for _ in 0..5 {
        let answer = lab.ask("b", "PUT", &path, focus.clone()).await;
        assert_eq!(answer.status(), 204);
    }
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
    // A read does not even wait for the writer.
    assert!(!change.is_finished() && first.is_finished());
    assert_eq!(lab.reading.known("a"), None);
    drop(free);
    change.await??;
    assert_eq!(first.await?, Err(Code::CONFLICT));
    Ok(())
}

#[tokio::test]
async fn an_older_answer_of_the_ledger_never_hides_a_newer_change() -> Result<()> {
    let lab = lab(|_| status(204)).await?;
    let r = &lab.reading;
    lab.turn("a", true)?;
    assert_eq!(r.known("a"), Some(true));
    // A look that began before a change, and ends after it.
    let begun = r.choice("a", |choice| choice.changes);
    lab.turn("a", false)?;
    r.keep("a", begun, true);
    assert_eq!(r.known("a"), Some(false));
    // A change that fails leaves nothing known, and the ledger is asked.
    lab.turn("a", true)?;
    let broken = "UPDATE reader_settings SET revision=-revision";
    r.db.write_with(|tx| Ok(tx.execute(broken, [])?))?;
    assert!(r.edit("a", off(), true).is_err());
    assert_eq!(r.known("a"), None);
    r.db.write_with(|tx| Ok(tx.execute(broken, [])?))?;
    assert_eq!(r.admit("a").await, Ok(()));
    assert_eq!(r.known("a"), Some(true));
    Ok(())
}

#[test]
fn erases_are_found_page_by_page() -> Result<()> {
    let root = tempfile::tempdir()?;
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let _inside = runtime.enter();
    let (reading, _stop) = reading(root.path())?;
    assert!(reading.erases()?.is_empty());
    // Every thousandth is open, also the first and the last one of a page.
    let fill = "INSERT INTO reader_sent(id,person,library,place,session)
        SELECT value*2,'p','l'||value,'here',iif(value%1000<2,NULL,'n-other')
        FROM json_each((SELECT json_group_array(n) FROM (
          WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM c WHERE n<3500) SELECT n FROM c)))";
    (reading.db).write_with(|tx| Ok(tx.execute(fill, [])?))?;
    let found: Vec<i64> = reading.erases()?.iter().map(|(id, ..)| id / 2).collect();
    assert_eq!(found, [1, 1000, 1001, 2000, 2001, 3000, 3001]);
    Ok(())
}
