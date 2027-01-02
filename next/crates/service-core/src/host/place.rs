//! A place near the person that passes requests on to this service. Without one
//! in the configuration nothing here runs, and every answer is as before.
use anyhow::{Result, ensure};
use axum::{
    Router,
    extract::Request,
    http::{HeaderMap, HeaderValue, header},
    middleware::{self, Next},
};
use sha2::{Digest, Sha256};

/// Below the name of the service, so that one cookie serves both.
pub(super) fn check(origin: &str, public_name: &str) -> Result<()> {
    let name = origin.strip_prefix("https://").unwrap_or_default();
    let below = name.strip_suffix(public_name).unwrap_or_default();
    ensure!(
        below.len() > 1
            && below.ends_with('.')
            && below.split_terminator('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            }),
        "place_origin needs https and a name below public_name"
    );
    Ok(())
}

const CONNECT: &str = "connect-src 'self' ipc:";

/// Lets the page ask the place. A browser keeps the policy of a page with the
/// page, so the mark of the page changes with it: a page stored without the
/// place is sent once more.
pub(super) fn allow(router: Router, origin: &str) -> Router {
    let digest = format!("{:x}", Sha256::digest(origin));
    let end = format!(".{}\"", &digest[..12]);
    let connect = format!("connect-src 'self' {origin} ipc:");
    router.layer(middleware::from_fn(
        move |mut request: Request, next: Next| {
            let (end, connect) = (end.clone(), connect.clone());
            async move {
                let plain = request.headers().clone();
                let marked = marks(&plain, &end);
                if let Some(marked) = &marked {
                    request
                        .headers_mut()
                        .insert(header::IF_NONE_MATCH, marked.clone());
                }
                let path = request.uri().path().to_owned();
                if marked.is_none() && (path == "/" || path.ends_with(".html")) {
                    request.headers_mut().remove(header::IF_NONE_MATCH);
                }
                let mut response = next.run(request).await;
                let headers = response.headers_mut();
                let policy = headers.get(header::CONTENT_SECURITY_POLICY);
                let Some(policy) = policy.and_then(|v| v.to_str().ok()) else {
                    return response;
                };
                let wider = policy.replacen(CONNECT, &connect, 1);
                if wider == policy {
                    return response;
                }
                if let Ok(wider) = HeaderValue::try_from(wider) {
                    headers.insert(header::CONTENT_SECURITY_POLICY, wider);
                }
                let tag = headers.get(header::ETAG).and_then(|v| v.to_str().ok());
                if let Some(tag) = tag.and_then(|v| v.strip_suffix('"'))
                    && let Ok(tag) = HeaderValue::try_from(format!("{tag}{end}"))
                {
                    headers.insert(header::ETAG, tag);
                }
                response
            }
        },
    ))
}

/// The marks of pages that were sent with this place, as the page knows them.
fn marks(asked: &HeaderMap, end: &str) -> Option<HeaderValue> {
    let own: Vec<String> = asked
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|v| Some(format!("{}\"", v.trim().strip_suffix(end)?)))
        .collect();
    (!own.is_empty()).then(|| HeaderValue::try_from(own.join(", ")).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::StatusCode, response::IntoResponse, routing::get};
    use tower::ServiceExt;

    #[test]
    fn a_place_stands_below_the_name_of_the_service() {
        for good in ["https://gz.next.test", "https://a.b.next.test"] {
            assert!(check(good, "next.test").is_ok(), "{good}");
        }
        for bad in [
            "https://next.test",
            "http://gz.next.test",
            "https://.next.test",
            "https://a..next.test",
            "https://gznext.test",
            "https://gz.next.test/",
            "https://gz.next.test:444",
            "https://*.next.test",
            "https://x;y.next.test",
            "https://evil.test/.next.test",
            "gz.next.test",
            "",
        ] {
            assert!(check(bad, "next.test").is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn a_page_stored_without_the_place_is_sent_once_more() -> Result<()> {
        async fn page(asked: HeaderMap) -> impl IntoResponse {
            let held = asked
                .get(header::IF_NONE_MATCH)
                .is_some_and(|v| v.to_str().is_ok_and(|v| v.contains("\"abc\"")));
            (
                if held {
                    StatusCode::NOT_MODIFIED
                } else {
                    StatusCode::OK
                },
                [
                    (header::ETAG, "\"abc\""),
                    (
                        header::CONTENT_SECURITY_POLICY,
                        "default-src 'self'; connect-src 'self' ipc: http://ipc.localhost; x",
                    ),
                ],
            )
        }
        let routes = Router::new().route("/", get(page)).route(
            "/plain",
            get(|asked: HeaderMap| async move {
                asked[header::IF_NONE_MATCH]
                    .to_str()
                    .unwrap_or_default()
                    .to_owned()
            }),
        );
        let app = allow(routes, "https://gz.next.test");
        let ask = async |path: &str, held: &str| {
            let request = Request::get(path)
                .header(header::IF_NONE_MATCH, held)
                .body(Body::empty())?;
            anyhow::Ok(app.clone().oneshot(request).await?)
        };
        let first = ask("/", "\"abc\"").await?;
        assert_eq!(first.status(), StatusCode::OK);
        assert_eq!(
            first.headers()[header::CONTENT_SECURITY_POLICY],
            "default-src 'self'; connect-src 'self' https://gz.next.test ipc: http://ipc.localhost; x"
        );
        let tag = first.headers()[header::ETAG].to_str()?.to_owned();
        assert!(tag.starts_with("\"abc.") && tag.len() == 18, "{tag}");
        for held in [tag.clone(), format!("\"x\", W/{tag}")] {
            let again = ask("/", &held).await?;
            assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
            assert_eq!(again.headers()[header::ETAG], *tag);
        }
        // Everything else passes as it is.
        let other = ask("/plain", "\"abc\"").await?;
        assert_eq!(
            axum::body::to_bytes(other.into_body(), 99).await?,
            "\"abc\""
        );
        Ok(())
    }
}
