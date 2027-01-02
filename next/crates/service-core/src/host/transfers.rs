//! Bound incoming bodies before buffering. Keep admission through the last
//! response byte. Blocking work also holds a copy if its client goes away.
use axum::{
    Router,
    body::Body,
    extract::Request,
    http::{StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
};
use futures_util::StreamExt;
use std::sync::Arc;
use tokio::sync::Semaphore;

use super::pack;
use signin::Who;
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) enum Deadline {
    Upload,
    Fixed(Duration),
}

impl Deadline {
    fn total(self, received: usize) -> Duration {
        match self {
            // Count only bytes that arrived. A chunked upload gets the same
            // allowance and a claimed Content-Length cannot buy time.
            Self::Upload => Duration::from_millis(30_000 + (received as u64).div_ceil(25))
                .min(Duration::from_secs(360)),
            Self::Fixed(total) => total,
        }
    }
}

pub(super) async fn read(
    body: Body,
    max: usize,
    deadline: Option<Deadline>,
) -> Result<axum::body::Bytes, StatusCode> {
    let Some(deadline) = deadline else {
        return tokio::time::timeout(super::BODY, axum::body::to_bytes(body, max))
            .await
            .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE);
    };
    let start = tokio::time::Instant::now();
    let idle = Duration::from_secs(if matches!(deadline, Deadline::Upload) {
        15
    } else {
        3
    });
    let mut stream = body.into_data_stream();
    let mut data = Vec::new();
    let mut progress = start;
    loop {
        let end = (start + deadline.total(data.len())).min(progress + idle);
        if tokio::time::Instant::now() >= end {
            return Err(StatusCode::REQUEST_TIMEOUT);
        }
        let Some(chunk) = tokio::time::timeout_at(end, stream.next())
            .await
            .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        else {
            return Ok(data.into());
        };
        let chunk = chunk.map_err(|_| StatusCode::BAD_REQUEST)?;
        if chunk.len() > max - data.len() {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        if !chunk.is_empty() {
            data.extend_from_slice(&chunk);
            progress = tokio::time::Instant::now();
        }
    }
}

pub(super) fn limit(
    router: Router,
    pack: bool,
    identify: impl Fn(&Request) -> Option<Who> + Clone + Send + Sync + 'static,
) -> Router {
    let unsigned = Arc::new(Semaphore::new(2));
    let agents = Arc::new(Semaphore::new(4));
    // SignIn accepts only the configured owner. All tabs and sessions of
    // that person share these slots. Reads cannot exhaust the PUT pool.
    let uploads = Arc::new(Semaphore::new(4));
    let objects = Arc::new(Semaphore::new(4));
    let pages = Arc::new(Semaphore::new(4));
    let watches = Arc::new(Semaphore::new(32));
    // A page asks for one of these at a time, and reads by itself without it.
    let follows = Arc::new(Semaphore::new(16));
    let searches = Arc::new(Semaphore::new(2));
    let commands = Arc::new(Semaphore::new(16));
    // Pages of the session list wait for each other. A page names them before
    // its body is read, so they never take a place of a send, stop or approval.
    let lists = Arc::new(Semaphore::new(48));
    let receipts = Arc::new(Semaphore::new(2));
    router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
        let upload =
            req.method() == axum::http::Method::PUT && req.uri().path().starts_with("/v1/uploads/");
        let mut signed_in = false;
        let pool = match req.uri().path() {
            "/v1/transcript" => Some(&pages),
            // A page without a watch knows nothing. Streams never take its place.
            "/v1/watch" => Some(&watches),
            "/v1/transcript/follow" => Some(&follows),
            "/v1/transcript/search" => Some(&searches),
            crate::PATH if crate::http::reads(req.headers(), "recent") => Some(&lists),
            crate::PATH | "/v1/commands/retry" => Some(&commands),
            _ if upload => Some(&uploads),
            path if path.starts_with("/v1/uploads/") => Some(&objects),
            _ => None,
        }
        .map(|person| {
            // The ordinary guard checks again after buffering, including revocation.
            let identity = identify(&req);
            signed_in = matches!(identity, Some(Who::Person { .. }));
            let (pool, total, reserve) = match identity {
                Some(Who::Person { .. }) => (
                    person,
                    super::BODY,
                    Arc::ptr_eq(person, &commands).then(|| receipts.clone()),
                ),
                Some(Who::AgentSession { .. }) => (&agents, Duration::from_secs(3), None),
                None => (&unsigned, Duration::from_secs(3), None),
            };
            let deadline = if upload && matches!(identity, Some(Who::Person { .. })) {
                Deadline::Upload
            } else {
                Deadline::Fixed(total)
            };
            req.extensions_mut().insert(deadline);
            (pool.clone(), reserve)
        });
        let pack = pack && signed_in && pack::wanted(req.method(), req.uri().path(), req.headers());
        async move {
            let Some((pool, receipts)) = pool else {
                return next.run(req).await;
            };
            let permit = match pool.try_acquire_owned() {
                Ok(slot) => slot,
                Err(_)
                    if req.uri().path() == crate::PATH
                        && req.method() == axum::http::Method::POST =>
                {
                    let Some(slot) = receipts.and_then(|r| r.try_acquire_owned().ok()) else {
                        return StatusCode::TOO_MANY_REQUESTS.into_response();
                    };
                    req.extensions_mut().insert(crate::http::ReceiptOnly);
                    slot
                }
                Err(_) => return StatusCode::TOO_MANY_REQUESTS.into_response(),
            };
            let slot = Arc::new(permit);
            req.extensions_mut().insert(slot.clone());
            let mut response = next.run(req).await;
            if pack {
                response = pack::pack(response).await;
            }
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("private, no-store, no-transform"),
            );
            response.map(move |body| {
                Body::from_stream(body.into_data_stream().inspect(move |_| {
                    let _ = &slot;
                }))
            })
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;
    fn person(_: &Request) -> Option<Who> {
        Some(Who::Person {
            subject: "user".into(),
        })
    }

    #[tokio::test]
    async fn retry_has_the_same_body_budget_as_a_prompt() {
        for uploads in [true, false] {
            let app = super::super::requests(
                || false,
                Router::new().fallback(|| async { "ok" }),
                uploads,
                |_| true,
                |_| Ok(()),
            );
            // A receipt replay can have a large body even with uploads off.
            for (path, limit) in [
                (crate::PATH, crate::http::COMMAND_LIMIT),
                ("/v1/commands/retry", crate::http::COMMAND_LIMIT),
                ("/v1/delivery-policy", 65536),
            ] {
                for len in [70_000, limit, limit + 1] {
                    let request = Request::post(path)
                        .body(Body::from("x".repeat(len)))
                        .unwrap();
                    let status = app.clone().oneshot(request).await.unwrap().status();
                    let allowed = len <= limit;
                    assert_eq!(status, if allowed { 200 } else { 413 }, "{path} {len}");
                }
            }
        }
    }

    /// Every path with a limit above 64 KiB, also those outside every pool.
    #[tokio::test]
    async fn only_an_identified_caller_sends_a_large_body() {
        let app = super::super::requests(
            || false,
            Router::new().fallback(|| async { "guard" }),
            true,
            |_| true,
            |req| match req.headers().contains_key("known") {
                true => Ok(()),
                false => Err(signin::Refusal::NoCredential),
            },
        );
        for path in [
            "/v1/uploads/a",
            crate::PATH,
            "/accounts/a/v1/commands",
            "/v1/commands/retry",
            "/v1/drafts/time",
            "/v1/drafts/library/mutations",
            "/v1/drafts/library/session/change",
            "/v1/drafts/library/purge",
            "/v1/translation/documents",
            "/v1/folders",
            "/v1/trash",
        ] {
            for (known, len, status) in
                [(true, 65537, 200), (false, 65536, 200), (false, 65537, 401)]
            {
                // Never ends, so nothing waits for the rest of a refused body.
                let more = len > 65536 && !known;
                let body = futures_util::stream::iter([Ok::<_, std::io::Error>("x".repeat(len))]);
                let body = if more {
                    Body::from_stream(body.chain(futures_util::stream::pending()))
                } else {
                    Body::from_stream(body)
                };
                let mut request = Request::post(path);
                if known {
                    request = request.header("known", "yes");
                }
                let answer = app.clone().oneshot(request.body(body).unwrap());
                let answer = tokio::time::timeout(Duration::from_secs(2), answer).await;
                let answer = answer.expect(path).unwrap();
                assert_eq!(answer.status(), status, "{path} {known} {len}");
            }
        }
    }

    #[tokio::test]
    async fn independent_limits_are_held_until_the_body_drops() {
        let app = limit(Router::new().fallback(|| async { "body" }), false, person);
        for (path, count) in [
            ("/v1/uploads/a", 4),
            ("/v1/transcript", 4),
            ("/v1/watch", 32),
            ("/v1/transcript/follow", 16),
            ("/v1/transcript/search", 2),
            (crate::PATH, 16),
        ] {
            let call = |path: &str| {
                app.clone()
                    .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            };
            let mut held = Vec::new();
            for _ in 0..count {
                let response = call(path).await.unwrap();
                assert_eq!(response.status(), 200);
                held.push(response);
            }
            assert_eq!(call(path).await.unwrap().status(), 429);
            // Streams of conversations never take the place of a watch.
            if path != "/v1/watch" {
                assert_eq!(call("/v1/watch").await.unwrap().status(), 200);
            }
            if path != crate::PATH {
                assert_eq!(call(crate::PATH).await.unwrap().status(), 200);
            }
            held.pop();
            assert_eq!(call(path).await.unwrap().status(), 200);
        }
    }

    #[tokio::test]
    async fn packs_only_the_reads_of_a_person_and_only_when_switched_on() {
        let text = || async { axum::Json("external text ".repeat(200)) };
        for (on, who, path, packed) in [
            (true, "person", "/v1/transcript", true),
            (true, "person", crate::PATH, true),
            (true, "person", "/v1/watch", false),
            (true, "person", "/v1/uploads/a", false),
            (true, "person", "/v1/account", false),
            (true, "agent", "/v1/transcript", false),
            (true, "nobody", crate::PATH, false),
            (false, "person", "/v1/transcript", false),
        ] {
            let app = limit(Router::new().fallback(text), on, move |req| match who {
                "person" => person(req),
                "agent" => Some(Who::AgentSession {
                    session: "n-a".into(),
                }),
                _ => None,
            });
            let req = Request::post(path)
                .header(header::ACCEPT_ENCODING, "gzip, br")
                .body(Body::empty())
                .unwrap();
            let r = app.oneshot(req).await.unwrap();
            assert_eq!(
                r.headers().contains_key(header::CONTENT_ENCODING),
                packed,
                "{on} {who} {path}"
            );
            if path != "/v1/account" {
                assert_eq!(
                    r.headers()[header::CACHE_CONTROL],
                    "private, no-store, no-transform"
                );
            }
        }
    }

    #[tokio::test]
    async fn no_compression_or_shared_storage_even_when_requested() {
        let app = limit(
            Router::new().fallback(|| async { "external text" }),
            false,
            person,
        );
        for path in ["/v1/uploads/a", "/v1/transcript", "/v1/watch", crate::PATH] {
            let req = Request::builder()
                .uri(path)
                .header(header::ACCEPT_ENCODING, "gzip, br")
                .header(header::COOKIE, "private")
                .body(Body::empty())
                .unwrap();
            let r = app.clone().oneshot(req).await.unwrap();
            assert!(!r.headers().contains_key(header::CONTENT_ENCODING));
            assert_eq!(
                r.headers()[header::CACHE_CONTROL],
                "private, no-store, no-transform"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn partial_bodies_expire_and_leave_person_routes_available() {
        let router = super::super::requests(
            || false,
            Router::new().fallback(|| async { "ok" }),
            true,
            |_| true,
            |_| Ok(()),
        );
        let app = limit(router, false, |req| {
            match req.headers()["role"].to_str().unwrap() {
                "person" => person(req),
                "agent" => Some(Who::AgentSession {
                    session: "n-agent".into(),
                }),
                _ => None,
            }
        });
        let call = |role: &str, path: &str, body: Body| {
            app.clone().oneshot(
                Request::builder()
                    .uri(path)
                    .method("POST")
                    .header("role", role)
                    .body(body)
                    .unwrap(),
            )
        };
        let mut pending = vec![];
        for (role, count) in [("unsigned", 2), ("agent", 4)] {
            for _ in 0..count {
                let partial = futures_util::stream::once(async { Ok::<_, std::io::Error>("x") })
                    .chain(futures_util::stream::pending());
                pending.push(tokio::spawn(call(
                    role,
                    crate::PATH,
                    Body::from_stream(partial),
                )));
            }
            tokio::task::yield_now().await;
            assert_eq!(
                call(role, crate::PATH, Body::empty())
                    .await
                    .unwrap()
                    .status(),
                429
            );
        }
        for tag in ["stop", "list", "prompt", "history"] {
            let body = Body::from(format!(r#"{{"tag":"{tag}"}}"#));
            assert_eq!(
                call("person", crate::PATH, body).await.unwrap().status(),
                200
            );
        }
        for path in ["/v1/transcript", "/v1/watch", "/v1/uploads/a"] {
            assert_eq!(
                call("person", path, Body::empty()).await.unwrap().status(),
                200
            );
        }
        tokio::time::advance(std::time::Duration::from_secs(4)).await;
        for job in pending {
            let response = tokio::time::timeout(std::time::Duration::from_millis(10), job)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(response.status(), 408);
        }
    }

    #[tokio::test]
    async fn waiting_lists_leave_every_place_of_a_send() {
        let app = limit(Router::new().fallback(|| async { "body" }), false, person);
        let call = |reads: &str| {
            let request = Request::post(crate::PATH).header("matrix-reads", reads);
            app.clone().oneshot(request.body(Body::empty()).unwrap())
        };
        let mut held = Vec::new();
        for (reads, count) in [("order,versions,recent", 48), ("order", 16)] {
            for _ in 0..count {
                held.push(call(reads).await.unwrap());
                assert_eq!(held.last().unwrap().status(), 200);
            }
        }
        assert_eq!(call("order,versions,recent").await.unwrap().status(), 429);
    }

    #[tokio::test]
    async fn saturated_commands_reserve_two_slots_only_for_receipts() {
        use crate::generated::{Problem, Request as Command, Response};
        use crate::http::{Backend, Caller};
        struct Read;
        impl Backend for Read {
            async fn execute(&self, _: Caller, command: Command) -> Result<Response, Problem> {
                assert!(matches!(command, Command::Lookup(_)));
                Err(crate::problem("operation", "never accepted", ""))
            }
        }
        let app = limit(
            crate::http::router(Read).layer(axum::Extension(Caller::Person {
                subject: "reader".into(),
            })),
            false,
            person,
        );
        let call = |body: &'static str| {
            app.clone().oneshot(
                Request::post(crate::PATH)
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
        };
        let lookup = r#"{"tag":"lookup","session":"n-a","operation":"one"}"#;
        let mut held = Vec::new();
        for _ in 0..16 {
            let response = call(lookup).await.unwrap();
            assert_eq!(response.status(), 409);
            held.push(response);
        }
        assert_eq!(
            call(r#"{"tag":"prompt","session":"n-a","operation":"two","text":"hello"}"#)
                .await
                .unwrap()
                .status(),
            429
        );
        for _ in 0..2 {
            let response = call(lookup).await.unwrap();
            assert_eq!(response.status(), 409);
            held.push(response);
        }
        assert_eq!(call(lookup).await.unwrap().status(), 429);
        held.pop();
        assert_eq!(call(lookup).await.unwrap().status(), 409);
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_person_upload_gets_fifteen_seconds_between_chunks() {
        let router = super::super::requests(
            || false,
            Router::new().fallback(|| async { "ok" }),
            true,
            |_| true,
            |_| Ok(()),
        );
        let app = limit(router, false, |req| {
            match req.headers()["role"].to_str().unwrap() {
                "person" => person(req),
                "agent" => Some(Who::AgentSession {
                    session: "n-a".into(),
                }),
                _ => None,
            }
        });
        let upload = "/v1/uploads/a";
        for (role, method, path, delays, status) in [
            ("person", "PUT", upload, vec![0, 14, 14], 200),
            ("person", "PUT", upload, vec![0, 16], 408),
            ("person", "PUT", upload, vec![0, 11, 11, 11], 408),
            ("unsigned", "PUT", upload, vec![0, 4], 408),
            ("agent", "PUT", upload, vec![0, 4], 408),
            ("person", "GET", upload, vec![0, 4], 408),
            ("person", "POST", crate::PATH, vec![0, 4], 408),
        ] {
            let chunks = futures_util::stream::iter(delays).then(|secs| async move {
                tokio::time::sleep(Duration::from_secs(secs)).await;
                Ok::<_, std::io::Error>("x")
            });
            let req = Request::builder()
                .uri(path)
                .method(method)
                .header("role", role)
                .body(Body::from_stream(chunks))
                .unwrap();
            assert_eq!(
                app.clone().oneshot(req).await.unwrap().status(),
                status,
                "{role} {method} {path}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn full_upload_at_fifty_kb_per_second_arrives_in_one_request() {
        use crate::join::uploads::LIMIT;
        let app = limit(
            super::super::requests(
                || false,
                Router::new()
                    .fallback(|bytes: axum::body::Bytes| async move {
                        assert_eq!(bytes.len(), LIMIT);
                        assert!(bytes.iter().all(|b| *b == 42));
                        "stored"
                    })
                    .layer(axum::extract::DefaultBodyLimit::max(LIMIT)),
                true,
                |_| true,
                |_| Ok(()),
            ),
            false,
            person,
        );
        for declared in [true, false] {
            let start = tokio::time::Instant::now();
            let chunks =
                futures_util::stream::iter((0..LIMIT).step_by(50_000)).then(|offset| async move {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    Ok::<_, std::io::Error>(vec![42u8; (LIMIT - offset).min(50_000)])
                });
            let mut req = Request::put("/v1/uploads/a");
            if declared {
                req = req.header(header::CONTENT_LENGTH, LIMIT);
            }
            let response = app
                .clone()
                .oneshot(req.body(Body::from_stream(chunks)).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            assert_eq!(start.elapsed().as_secs(), 336);
        }
    }

    #[tokio::test]
    async fn a_fifth_upload_is_refused_without_blocking_reads_or_commands() {
        let app = limit(Router::new().fallback(|| async { "ok" }), false, person);
        let put = || {
            app.clone()
                .oneshot(Request::put("/v1/uploads/a").body(Body::empty()).unwrap())
        };
        let mut held = Vec::new();
        for _ in 0..4 {
            let r = put().await.unwrap();
            assert_eq!(r.status(), 200);
            held.push(r);
        }
        assert_eq!(put().await.unwrap().status(), 429);
        for path in [crate::PATH, "/v1/uploads/a", "/v1/transcript"] {
            let req = Request::get(path).body(Body::empty()).unwrap();
            assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 200);
        }
        held.pop();
        assert_eq!(put().await.unwrap().status(), 200);
    }

    #[test]
    fn transfer_budget_is_size_based_and_capped() {
        let total = |n| Deadline::Upload.total(n).as_millis();
        assert_eq!(total(0), 30_000);
        assert_eq!(total(1_000_000), 70_000);
        assert_eq!(total(crate::join::uploads::LIMIT), 360_000);
    }
}
