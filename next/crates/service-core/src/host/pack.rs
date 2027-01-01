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

pub(super) async fn pack(response: Response) -> Response {
    let (mut parts, body) = response.into_parts();
    // The signed-in API marks every response, including refusals. Keep
    // the guard through the blocking task and until the body is polled.
    let check = match parts.extensions.remove::<Packing>() {
        Some(Packing::Read(browser)) => Some(browser),
        // Only the bare transport has no ledger. A ledger response that
        // lost its decision on the way out must stay plain.
        None if !parts.headers.contains_key(LEDGER_HEADER) => None,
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
    let Ok(Some(packed)) = tokio::task::spawn_blocking(move || squeeze(&plain)).await else {
        return failed();
    };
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
fn squeeze(plain: &[u8]) -> Option<Vec<u8>> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if KEY.get().is_none() {
        let mut key = [0; 32];
        getrandom::fill(&mut key).ok()?;
        let _ = KEY.set(key);
    }
    let digest = Sha256::new()
        .chain_update(KEY.get()?)
        .chain_update(plain)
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
                let bytes = squeeze(format!("{text}{i}").as_bytes()).unwrap();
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

    #[test]
    fn new_secret_fields_require_a_packing_review() {
        // Include nested wire types, not just today's RecordPage fields.
        let mut owner = "";
        let mut found = Vec::new();
        for line in include_str!("../../../service-wire/src/generated.rs").lines() {
            if let Some(name) = line.strip_prefix("pub struct ") {
                owner = name.split_whitespace().next().unwrap();
            }
            if let Some(field) = line.trim().strip_prefix("pub ")
                && let Some((name, ty)) = field.split_once(": ")
                && ([
                    "token",
                    "secret",
                    "password",
                    "credential",
                    "cookie",
                    "bearer",
                    "private_key",
                    "api_key",
                    "authorization",
                    "sign_in",
                    "signin",
                ]
                .iter()
                .any(|word| field.to_ascii_lowercase().contains(word))
                    || ty.contains("Editing")
                    || ty.contains("QueueView"))
            {
                found.push((owner, name));
            }
        }
        assert_eq!(
            found,
            [
                ("AutomationCommand", "token"),
                ("AutomationResult", "token"),
                ("Editing", "token"),
                ("QueueLease", "editing"),
                ("QueueView", "editing"),
                ("RecordPage", "stopped_queue"),
                ("RecordPage", "queue")
            ]
        );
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
            .extension(Packing::Read(crate::http::Browser(Arc::new(move || {
                check.load(Ordering::SeqCst)
            }))))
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
