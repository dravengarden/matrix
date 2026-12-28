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

pub(super) fn limit(router: Router) -> Router {
    let objects = Arc::new(Semaphore::new(8));
    let pages = Arc::new(Semaphore::new(8));
    let watches = Arc::new(Semaphore::new(32));
    let commands = Arc::new(Semaphore::new(16));
    router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
        let pool = match req.uri().path() {
            "/v1/transcript" => Some(&pages),
            "/v1/watch" => Some(&watches),
            crate::PATH => Some(&commands),
            path if path.starts_with("/v1/uploads/") => Some(&objects),
            _ => None,
        }
        .cloned();
        async move {
            let Some(pool) = pool else {
                return next.run(req).await;
            };
            let Ok(permit) = pool.try_acquire_owned() else {
                return StatusCode::TOO_MANY_REQUESTS.into_response();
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

    #[tokio::test]
    async fn independent_limits_are_held_until_the_body_drops() {
        let app = limit(Router::new().fallback(|| async { "body" }));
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
        let app = limit(Router::new().fallback(|| async { "external text" }));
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
}
