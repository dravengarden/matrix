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

use signin::Who;
use std::time::Duration;

#[derive(Clone, Copy)]
pub(super) struct Deadline {
    total: Duration,
    idle: Duration,
}

// Keep the total allowance for large, progressing uploads, but drop
// stalled bodies promptly even when the client remains connected.
pub(super) async fn read(
    body: Body,
    max: usize,
    deadline: Option<Deadline>,
) -> Result<axum::body::Bytes, StatusCode> {
    let total = deadline.map_or(super::BODY, |d| d.total);
    tokio::time::timeout(total, async {
        let Some(deadline) = deadline else {
            return axum::body::to_bytes(body, max)
                .await
                .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE);
        };
        let mut stream = body.into_data_stream();
        let mut data = Vec::new();
        while let Some(chunk) = tokio::time::timeout(deadline.idle, stream.next())
            .await
            .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
        {
            let chunk = chunk.map_err(|_| StatusCode::BAD_REQUEST)?;
            if chunk.len() > max - data.len() {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            data.extend_from_slice(&chunk);
        }
        Ok(data.into())
    })
    .await
    .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
}

pub(super) fn limit(
    router: Router,
    identify: impl Fn(&Request) -> Option<Who> + Clone + Send + Sync + 'static,
) -> Router {
    let unsigned = Arc::new(Semaphore::new(2));
    let agents = Arc::new(Semaphore::new(4));
    let objects = Arc::new(Semaphore::new(8));
    let pages = Arc::new(Semaphore::new(8));
    let watches = Arc::new(Semaphore::new(32));
    let commands = Arc::new(Semaphore::new(16));
    let receipts = Arc::new(Semaphore::new(2));
    router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
        let pool = match req.uri().path() {
            "/v1/transcript" => Some(&pages),
            "/v1/watch" => Some(&watches),
            crate::PATH => Some(&commands),
            path if path.starts_with("/v1/uploads/") => Some(&objects),
            _ => None,
        }
        .map(|person| {
            // The ordinary guard checks again after buffering, including revocation.
            let identity = identify(&req);
            let (pool, total, reserve) = match identity {
                Some(Who::Person { .. }) => (person, super::BODY, Some(receipts.clone())),
                Some(Who::AgentSession { .. }) => (&agents, Duration::from_secs(3), None),
                None => (&unsigned, Duration::from_secs(3), None),
            };
            let idle = if matches!(identity, Some(Who::Person { .. }))
                && req.method() == axum::http::Method::PUT
                && req.uri().path().starts_with("/v1/uploads/")
            {
                Duration::from_secs(15)
            } else {
                Duration::from_secs(3)
            };
            req.extensions_mut().insert(Deadline { total, idle });
            (pool.clone(), reserve)
        });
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
    async fn independent_limits_are_held_until_the_body_drops() {
        let app = limit(Router::new().fallback(|| async { "body" }), person);
        for (path, count) in [
            ("/v1/uploads/a", 8),
            ("/v1/transcript", 8),
            ("/v1/watch", 32),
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
            if path != crate::PATH {
                assert_eq!(call(crate::PATH).await.unwrap().status(), 200);
            }
            held.pop();
            assert_eq!(call(path).await.unwrap().status(), 200);
        }
    }

    #[tokio::test]
    async fn no_compression_or_shared_storage_even_when_requested() {
        let app = limit(Router::new().fallback(|| async { "external text" }), person);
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
        let router =
            super::super::requests(Router::new().fallback(|| async { "ok" }), true, |_| true);
        let app = limit(router, |req| {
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
        let router =
            super::super::requests(Router::new().fallback(|| async { "ok" }), true, |_| true);
        let app = limit(router, |req| {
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
}
