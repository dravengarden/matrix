//! Pack what a signed-in person reads. Only whole answers of the two large
//! reads, each in a stream of its own, so nothing is ever packed together
//! with another answer. Sign-in, accounts, files and the watch stay as they
//! are, and no header is packed. Off unless `pack_reads` is set.
use axum::{
    body::Body,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::Response,
};
use flate2::{Compression, GzBuilder};
use std::io::Write;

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
    Response::from_parts(parts, packed.into())
}

fn failed() -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    response
}

/// The length of a packed answer says something about its text. A field of
/// random length in front of it blurs that.
fn squeeze(plain: &[u8]) -> Option<Vec<u8>> {
    let mut noise = [0; 1];
    getrandom::fill(&mut noise).ok()?;
    let mut out = GzBuilder::new()
        .extra(vec![0; usize::from(noise[0])])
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
        let mut lengths = std::collections::BTreeSet::new();
        for _ in 0..20 {
            let packed = pack(answer("application/json", 200, &text)).await;
            assert_eq!(packed.headers()[header::CONTENT_ENCODING], "gzip");
            let bytes = axum::body::to_bytes(packed.into_body(), usize::MAX)
                .await
                .unwrap();
            assert!(
                bytes.len() < text.len() / 10,
                "{} of {}",
                bytes.len(),
                text.len()
            );
            lengths.insert(bytes.len());
            let mut plain = String::new();
            flate2::read::GzDecoder::new(&bytes[..])
                .read_to_string(&mut plain)
                .unwrap();
            assert_eq!(plain, text);
        }
        assert!(lengths.len() > 5, "{lengths:?}");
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
    fn only_the_two_reads_of_a_browser_that_unpacks() {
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
            "/v1/tree",
            "/v1/account",
            "/v1/uploads/a",
            "/v1/projects",
        ] {
            assert!(!wanted(&Method::POST, path, &with("gzip")), "{path}");
        }
        assert!(!wanted(&Method::GET, crate::PATH, &with("gzip")));
    }
}
