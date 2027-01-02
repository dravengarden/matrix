//! Pack transcript, list and unleased history reads for a signed-in person,
//! each in its own stream. Sign-in, accounts, files and the watch stay as they
//! are, and no header is packed. Off unless `pack_reads` is set.
use crate::http::{LEDGER_HEADER, Packing};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::Response,
};
use flate2::{Compression, GzBuilder};
use sha2::{Digest, Sha256};
use std::{io::Write, sync::OnceLock};

/// Fits the first packets of a new connection anyway.
const SMALL: usize = 1024;

pub(super) fn wanted(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    *method == Method::POST
        && matches!(path, "/v1/transcript" | crate::PATH)
        && headers
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| {
                v.split(',').any(|part| {
                    let mut part = part.split(';').map(str::trim);
                    part.next().is_some_and(|n| n.eq_ignore_ascii_case("gzip"))
                        && !part.any(|q| matches!(q, "q=0" | "q=0.0" | "q=0.00" | "q=0.000"))
                })
            })
}

#[cfg(test)]
#[derive(Clone)]
struct Probe(std::sync::Arc<dyn Fn() + Send + Sync>);

pub(super) async fn pack(response: Response) -> Response {
    let (mut parts, body) = response.into_parts();
    // The signed-in API marks every response, including refusals. Keep
    // the guard through the blocking task and until the body is polled.
    let (check, slot) = match parts.extensions.remove::<Packing>() {
        Some(Packing::Read(browser, slot)) => (Some(browser), slot),
        // Only the bare transport has no ledger. A ledger response that
        // lost its decision on the way out must stay plain.
        None if !parts.headers.contains_key(LEDGER_HEADER) => (None, None),
        _ => return Response::from_parts(parts, body),
    };
    let json = parts
        .headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
    // The guard outside the routes makes a stream of every body and names the
    // length of the ones that are whole.
    let whole = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .or_else(|| axum::body::HttpBody::size_hint(&body).exact());
    if parts.status != StatusCode::OK
        || !json
        || parts.headers.contains_key(header::CONTENT_ENCODING)
        || whole.is_none_or(|n| n < SMALL as u64)
    {
        return Response::from_parts(parts, body);
    }
    // The length is known, so the answer is in memory already. The guard cuts
    // it short when the person signed out meanwhile: then nothing is given.
    let plain = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(plain) if whole == Some(plain.len() as u64) => plain,
        _ => return failed(),
    };
    // A list or record can have a new order on every read. Its authorized
    // version excludes that counter. Other replies use their exact bytes.
    let version = parts.headers.get("matrix-version").cloned();
    #[cfg(test)]
    let probe = parts.extensions.remove::<Probe>();
    let Ok(Some((packed, cost))) = tokio::task::spawn_blocking(move || {
        // Cancelling the HTTP future does not cancel blocking work.
        let _slot = slot;
        #[cfg(test)]
        if let Some(probe) = probe {
            (probe.0)();
        }
        let since = std::time::Instant::now();
        let packed = squeeze(&plain, version.as_ref())?;
        let cost = timings::Packed {
            raw: plain.len() as u64,
            took: since.elapsed(),
        };
        Some((packed, cost))
    })
    .await
    else {
        return failed();
    };
    parts.extensions.insert(cost);
    parts
        .headers
        .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    parts
        .headers
        .insert(header::CONTENT_LENGTH, packed.len().into());
    let body = Body::from_stream(futures_util::stream::once(async move {
        if check.is_some_and(|browser| !(browser.0)()) {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        Ok(axum::body::Bytes::from(packed))
    }));
    Response::from_parts(parts, body)
}

fn failed() -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    response
}

/// Repeating the same bytes within a service lifetime must give the
/// same padding. The random process key never enters the gzip stream.
/// This blurs length differences, it does not hide conversation size.
fn squeeze(plain: &[u8], version: Option<&HeaderValue>) -> Option<Vec<u8>> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if KEY.get().is_none() {
        let mut key = [0; 32];
        getrandom::fill(&mut key).ok()?;
        let _ = KEY.set(key);
    }
    let digest = Sha256::new()
        .chain_update(KEY.get()?)
        .chain_update(version.map_or(plain, HeaderValue::as_bytes))
        .finalize();
    let noise = u16::from_le_bytes([digest[0], digest[1]]) & 1023;
    let mut out = GzBuilder::new()
        .extra(vec![0; usize::from(noise)])
        .write(Vec::with_capacity(plain.len() / 4), Compression::new(5));
    out.write_all(plain).ok()?;
    out.finish().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[tokio::test]
    async fn packs_large_json_only_and_blurs_its_length() {
        let text = format!(
            r#"{{"items":[{}]}}"#,
            vec![r#"{"state":"delivered"}"#; 400].join(",")
        );
        let answer = |kind: &str, status: u16, text: &str| {
            Response::builder()
                .status(status)
                .header(header::CONTENT_TYPE, kind)
                .body(Body::from(text.to_owned()))
                .unwrap()
        };
        let mut previous = None;
        for _ in 0..20 {
            let packed = pack(answer("application/json", 200, &text)).await;
            assert_eq!(packed.headers()[header::CONTENT_ENCODING], "gzip");
            let bytes = axum::body::to_bytes(packed.into_body(), usize::MAX)
                .await
                .unwrap();
            assert!(
                bytes.len() < text.len() / 10 + 1023,
                "{} of {}",
                bytes.len(),
                text.len()
            );
            let noise = u16::from_le_bytes([bytes[10], bytes[11]]);
            assert!(noise <= 1023);
            if let Some(last) = previous.replace(bytes.clone()) {
                assert_eq!(last, bytes);
            }
            let mut plain = String::new();
            flate2::read::GzDecoder::new(&bytes[..])
                .read_to_string(&mut plain)
                .unwrap();
            assert_eq!(plain, text);
        }
        let lengths = (0..20)
            .map(|i| {
                let bytes = squeeze(format!("{text}{i}").as_bytes(), None).unwrap();
                u16::from_le_bytes([bytes[10], bytes[11]])
            })
            .collect::<std::collections::BTreeSet<_>>();
        assert!(lengths.len() > 5);
        for (kind, status, text) in [
            ("application/json", 200, "{}"),
            ("application/json", 409, text.as_str()),
            ("application/x-ndjson", 200, text.as_str()),
            ("application/octet-stream", 200, text.as_str()),
        ] {
            let plain = pack(answer(kind, status, text)).await;
            assert!(!plain.headers().contains_key(header::CONTENT_ENCODING));
        }
    }

    #[tokio::test]
    async fn packs_the_stream_of_the_guard_and_refuses_one_cut_short() {
        for (named, status) in [(3000, 200), (4000, 500)] {
            let pieces = [
                Ok::<_, std::io::Error>("a".repeat(1500)),
                Ok("b".repeat(1500)),
            ];
            let answer = Response::builder()
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::CONTENT_LENGTH, named)
                .body(Body::from_stream(futures_util::stream::iter(pieces)))
                .unwrap();
            let packed = pack(answer).await;
            assert_eq!(packed.status(), status);
            let bytes = axum::body::to_bytes(packed.into_body(), usize::MAX)
                .await
                .unwrap();
            assert_eq!(bytes.is_empty(), status == 500);
        }
    }

    #[test]
    fn only_the_two_paths_of_a_browser_that_unpacks() {
        let with = |value: &'static str| {
            HeaderMap::from_iter([(header::ACCEPT_ENCODING, HeaderValue::from_static(value))])
        };
        for path in ["/v1/transcript", crate::PATH] {
            assert!(wanted(
                &Method::POST,
                path,
                &with("deflate, gzip;q=1.0, br")
            ));
            assert!(!wanted(&Method::POST, path, &with("br")));
            assert!(!wanted(&Method::POST, path, &with("gzip;q=0")));
            assert!(!wanted(&Method::POST, path, &HeaderMap::new()));
        }
        for path in [
            "/v1/watch",
            "/v1/transcript/follow",
            "/v1/transcript/search",
            "/auth/sign-in",
            "/auth/sign-out",
            "/v1/commands/retry",
            "/v1/tree",
            "/v1/account",
            "/v1/uploads/a",
            "/v1/projects",
        ] {
            assert!(!wanted(&Method::POST, path, &with("gzip")), "{path}");
        }
        assert!(!wanted(&Method::GET, crate::PATH, &with("gzip")));
    }

    #[tokio::test]
    async fn changing_only_the_read_order_keeps_the_version_padding() {
        for tag in ["listing", "record"] {
            let mut pads = std::collections::BTreeSet::new();
            for order in 1..=20 {
                let text = serde_json::json!({"tag":tag, "order":order, "text":"x".repeat(4096)})
                    .to_string();
                let response = Response::builder()
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("matrix-version", "same-authorized-view")
                    .body(Body::from(text))
                    .unwrap();
                let bytes = axum::body::to_bytes(pack(response).await.into_body(), usize::MAX)
                    .await
                    .unwrap();
                pads.insert(u16::from_le_bytes([bytes[10], bytes[11]]));
            }
            assert_eq!(pads.len(), 1, "{tag}");
        }
    }

    #[tokio::test]
    async fn forty_cancelled_transcript_reads_keep_the_four_packers_bounded() {
        use axum::{Extension, Router, routing::post};
        use std::{sync::Arc, time::Duration};
        use tokio::sync::OwnedSemaphorePermit;
        use tower::ServiceExt;

        // Hold each blocking job until its HTTP future has been dropped.
        let (started, mut jobs) = tokio::sync::mpsc::unbounded_channel();
        let routes = Router::new().route(
            "/v1/transcript",
            post(
                move |Extension(slot): Extension<Arc<OwnedSemaphorePermit>>| async move {
                    let pool = slot.semaphore().clone();
                    let probe = Probe(Arc::new(move || {
                        let (release, wait) = std::sync::mpsc::channel();
                        started.send((pool.clone(), release)).unwrap();
                        wait.recv_timeout(Duration::from_secs(10)).unwrap();
                    }));
                    (Extension(probe), axum::Json("x".repeat(300_000)))
                },
            ),
        );
        let routes = crate::http::marked(routes, "ledger".into())
            .layer(Extension(crate::http::Browser(Arc::new(|| true))));
        let app = super::super::transfers::limit(routes, true, |_| {
            Some(signin::Who::Person {
                subject: "user".into(),
            })
        });
        let read = || {
            app.clone().oneshot(
                axum::http::Request::post("/v1/transcript")
                    .header(header::ACCEPT_ENCODING, "gzip")
                    .body(Body::empty())
                    .unwrap(),
            )
        };
        for _ in 0..10 {
            let mut held = Vec::new();
            for _ in 0..4 {
                let request = tokio::spawn(read());
                held.push(
                    tokio::time::timeout(Duration::from_secs(5), jobs.recv())
                        .await
                        .unwrap()
                        .unwrap(),
                );
                request.abort();
                assert!(request.await.unwrap_err().is_cancelled());
            }
            let pool = held[0].0.clone();
            assert_eq!(pool.available_permits(), 0);
            assert_eq!(
                read().await.unwrap().status(),
                StatusCode::TOO_MANY_REQUESTS
            );
            for (_, release) in held {
                release.send(()).unwrap();
            }
            drop(
                tokio::time::timeout(Duration::from_secs(5), pool.acquire_many(4))
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
    }

    #[test]
    fn new_read_fields_require_a_packing_review() {
        use crate::generated as wire;
        // No rest patterns. Adding even an innocuously named field to a
        // reachable wire type must stop the build until it is reviewed.
        macro_rules! allowed {
            ($($ty:ident { $($field:ident)* })*) => {
                $(let _ = |wire::$ty { $($field: _),* }: wire::$ty| {}; )*
            };
        }
        allowed! {
            RecordPage { tag summary items next stopped_queue queue pause_mark }
            QueueView { prompts editing }
            Editing { id token }
            PageCursor { position }
            Entry { origin from_session steers prompt text content state moved }
            Unknown { tag attempt_id link reason }
            Ended { tag reason }
            Running { tag approval }
            Approval { tag epoch sequence request question reference options }
            Sending { tag attempt_id }
            Kept { tag reason }
            Delivered { tag reply reference }
            Waiting { tag reason }
            Unavailable { tag reason }
            Queued { tag }
            Held { tag reason }
            UploadPart { r#type digest name }
            SteerView { operation text state reason from_session }
            CallOrigin { call child }
            CallAsks { items ids revision until_ms }
            CallAsk { id agent purpose summary preset }
            Summary { call_asks task passive broken updating split_place background watching review_model order automation automation_state
                trash_root trash_kept trash_kept_reason trash_version trash_content
                trash_waited_ms policy_revision memory_notice automatic agent update
                login_scope handoff_version fork_account continued_from handoff_resumed
                parent call calls_open steer wrap options mode trashed_ms files tree
                folder changes repository extensions pulls worktree calls commands muted
                forked paused drafts clear again holds title created_ms changed_ms last
                activity approvals questions queued context session provider project
                start issue worker }
            WorkerView { attempt_id state reason }
            InputIssue { input_id state reason }
            Refused { tag reason }
            Starting { tag attempt_id reason }
            Pending { tag reason }
            Ready { tag }
            UsageContext { used size observed_at_ms }
            Forked { session before }
            DeliveryTarget { worker_epoch turn_id }
            SteerTarget { prompt checkpoint target }
            CallView { preset selection id purpose state notice notice_reason error }
            ReviewSelection { task captured }
            CapturedSelection { path blob base commit }
            UpdatePlan { source target epoch current version scheduled }
            Updating { source target automatic since }
            AgentRef { id revision }
            AutoPolicy { enabled revision }
            Watching { count oldest inputs }
            SplitPlace { runtime files }
            Listing { tag sessions next }
            Transcript { events first last }
            Event { card position prompt answer frame }
            PinMeta { presentation unpinned id session first last digest title created }
            Presentation { path revision summary agent_title feedback }
        }
        let _ = |v: wire::Visible| match v {
            wire::Visible::Held(_)
            | wire::Visible::Waiting(_)
            | wire::Visible::Delivered(_)
            | wire::Visible::Kept(_)
            | wire::Visible::Sending(_)
            | wire::Visible::Running(_)
            | wire::Visible::Ended(_)
            | wire::Visible::Unknown(_) => (),
        };
        let _ = |v: wire::Wait| match v {
            wire::Wait::Approval(_)
            | wire::Wait::Queued(_)
            | wire::Wait::Unknown(_)
            | wire::Wait::Unavailable(_) => (),
        };
        let _ = |v: wire::Start| match v {
            wire::Start::Ready(_)
            | wire::Start::Unknown(_)
            | wire::Start::Held(_)
            | wire::Start::Pending(_)
            | wire::Start::Starting(_)
            | wire::Start::Refused(_) => (),
        };
        // The compact transcript wrappers are private to the reader.
        // Check their complete declarations and the inline text-run object.
        let reader: String = include_str!("../join/reads.rs")
            .split_whitespace()
            .collect();
        for shape in [
            "structOverlap<'a>{events:&'a[Event],first:u64,last:u64,reuse:usize,}",
            "structScreen{screen:[Packet;2],}",
            "enumPart{Literal(Box<Event>),Run(Value),}",
            r#"enumPacket{Plain(Transcript),Packed{first:u64,last:u64,pieces:Vec<Part>,#[serde(skip_serializing_if="Option::is_none")]worker:Option<String>,},}"#,
            r#"Part::Run(json!({"position":first.position,"seq":seq,"texts":texts,"left":shell.left.strip_prefix(prefix)?,"middle":shell.middle,"right":shell.right,"text_first":shell.text_first}))"#,
        ] {
            assert!(reader.contains(shape), "review transcript shape {shape}");
        }
    }

    #[tokio::test]
    async fn only_three_reads_round_trip_and_an_edit_never_shares_the_stream() {
        use crate::{generated as wire, http};
        use axum::{Extension, Json, routing::post};
        use serde_json::json;
        use tower::ServiceExt;

        struct Fixture;
        impl http::Backend for Fixture {
            async fn execute(
                &self,
                _: http::Caller,
                request: wire::Request,
            ) -> Result<wire::Response, wire::Problem> {
                let summary = json!({"session":"n-a","title":"title","options":[{"id":"model","values":["outside ".repeat(250)]}],"created_ms":1,
                    "changed_ms":2,"activity":"idle","approvals":0,"questions":0,"queued":0,
                    "last":1,"provider":"codex","start":{"tag":"ready"}});
                let value = match request {
                    wire::Request::ListSessions(_) => json!({"tag":"listing","sessions":[summary]}),
                    wire::Request::History(q) => {
                        let mut record = json!({"tag":"record","summary":summary,"items":[]});
                        record["summary"]["session"] = json!(q.session);
                        if q.session != "n-a" {
                            record[if q.session == "n-b" {
                                "queue"
                            } else {
                                "stopped_queue"
                            }] = json!({"prompts":["q"],"editing":{"id":"q","token":"keep-private"}});
                        }
                        record
                    }
                    wire::Request::Reasons(_) => {
                        json!({"tag":"record","summary":summary,"items":[]})
                    }
                    wire::Request::Lookup(_) => json!({"tag":"lookup_result","operation":"op",
                        "record":{"tag":"record","summary":summary,"items":[]}}),
                    _ => unreachable!(),
                };
                Ok(serde_json::from_value(value).unwrap())
            }
        }
        let routes = http::commands(Fixture)
            .route(
                "/v1/transcript",
                post(|| async {
                    Json(json!({"events":[{"position":1,
                "frame":"text".repeat(600)}],"first":1,"last":1}))
                }),
            )
            .route(
                "/v1/account",
                post(|| async { Json(json!({"credential":"x".repeat(2000)})) }),
            );
        let routes = http::marked(routes, "ledger".into())
            .layer(Extension(http::Browser(std::sync::Arc::new(|| true))))
            .layer(Extension(http::Caller::Person {
                subject: "user".into(),
            }));
        let app = super::super::transfers::limit(routes, true, |_| {
            Some(signin::Who::Person {
                subject: "user".into(),
            })
        });
        for (path, ask, eligible) in [
            ("/v1/transcript", json!({}), true),
            (crate::PATH, json!({"tag":"list"}), true),
            (crate::PATH, json!({"tag":"reasons","session":"n-a"}), false),
            (crate::PATH, json!({"tag":"history","session":"n-a"}), true),
            (crate::PATH, json!({"tag":"history","session":"n-b"}), false),
            (crate::PATH, json!({"tag":"history","session":"n-c"}), false),
            (
                crate::PATH,
                json!({"tag":"lookup","session":"n-a","operation":"op"}),
                false,
            ),
            ("/v1/account", json!({}), false),
        ] {
            for reads in ["", "versions,choices_once,queue_lease"] {
                let mut reference = Vec::new();
                for enc in ["identity", "gzip"] {
                    let req = axum::http::Request::post(path)
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(header::ACCEPT_ENCODING, enc)
                        .header(http::READS, reads)
                        .body(Body::from(ask.to_string()))
                        .unwrap();
                    let answer = app.clone().oneshot(req).await.unwrap();
                    assert_eq!(answer.status(), 200, "{path} {ask}");
                    let packed = answer.headers().contains_key(header::CONTENT_ENCODING);
                    assert_eq!(packed, eligible && enc == "gzip", "{path} {ask} {reads}");
                    let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX)
                        .await
                        .unwrap();
                    if enc == "identity" {
                        reference = bytes.to_vec();
                        continue;
                    }
                    let mut decoded = Vec::new();
                    if packed {
                        flate2::read::GzDecoder::new(&bytes[..])
                            .read_to_end(&mut decoded)
                            .unwrap();
                    } else {
                        decoded.extend_from_slice(&bytes);
                        if ask["tag"] == "history" && !reads.is_empty() {
                            assert!(String::from_utf8_lossy(&decoded).contains("keep-private"));
                        }
                    }
                    assert_eq!(decoded, reference);
                }
            }
        }
    }

    #[tokio::test]
    async fn ledger_response_without_a_decision_stays_plain() {
        let response = Response::builder()
            .header(LEDGER_HEADER, "ledger")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("x".repeat(4096)))
            .unwrap();
        assert!(
            !pack(response)
                .await
                .headers()
                .contains_key(header::CONTENT_ENCODING)
        );
    }

    #[tokio::test]
    async fn sign_out_before_delivery_withholds_the_packed_bytes() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let active = Arc::new(AtomicBool::new(true));
        let check = active.clone();
        let response = Response::builder()
            .extension(Packing::Read(
                crate::http::Browser(Arc::new(move || check.load(Ordering::SeqCst))),
                None,
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("x".repeat(4096)))
            .unwrap();
        let packed = pack(response).await;
        assert_eq!(packed.headers()[header::CONTENT_ENCODING], "gzip");
        active.store(false, Ordering::SeqCst);
        assert!(
            axum::body::to_bytes(packed.into_body(), usize::MAX)
                .await
                .is_err()
        );
    }
}
