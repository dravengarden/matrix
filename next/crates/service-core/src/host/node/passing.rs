//! The one way from a node to the main. Every request that the node does not
//! answer goes here as it came, whatever it is, and is sent once. Only the page
//! repeats, by its operation.
use super::{Main, wire};
use anyhow::{Context, Result, ensure};
use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};
use std::time::Duration;

/// A larger answer is none of the main's.
const MOST: usize = 64 << 20;

#[derive(Clone)]
pub(super) struct Way {
    client: reqwest::Client,
    main: reqwest::Url,
    token: HeaderValue,
    name: HeaderValue,
}

/// What only concerns one connection.
fn of_connection(name: &HeaderName) -> bool {
    [
        header::CONNECTION,
        header::TRANSFER_ENCODING,
        header::TE,
        header::TRAILER,
        header::UPGRADE,
        header::CONTENT_LENGTH,
    ]
    .contains(name)
        || name == "keep-alive"
}

pub(super) struct Answered {
    pub(super) answer: Response,
    /// The main says that it changed nothing.
    pub(super) read: bool,
    /// What the copy lacks of the state after it.
    pub(super) news: Option<Bytes>,
}

impl Way {
    pub(super) fn new(to: &Main, name: &str) -> Result<Self> {
        let main: reqwest::Url = to.main.parse()?;
        ensure!(
            main.scheme() == "http" && main.path() == "/",
            "the way to the main is plain HTTP to this host"
        );
        let token = std::fs::read_to_string(&to.credential).context("credential of the node")?;
        let mut token = HeaderValue::from_str(token.trim())?;
        token.set_sensitive(true);
        Ok(Self {
            client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(4))
                .pool_idle_timeout(Duration::from_secs(60))
                .tcp_keepalive(Duration::from_secs(15))
                .build()?,
            main,
            token,
            name: HeaderValue::from_str(name)?,
        })
    }

    fn to(&self, path: &str) -> Result<reqwest::Url> {
        // Joined as text: a path such as `//x` must not name another host.
        Ok(format!("{}{path}", self.main.as_str().trim_end_matches('/')).parse()?)
    }

    /// A question of the node itself.
    pub(super) async fn ask(&self, path: &str, body: Vec<u8>, most: Duration) -> Result<Bytes> {
        let answer = self
            .client
            .post(self.to(path)?)
            .header(header::HOST, &self.name)
            .header(header::CONTENT_TYPE, "application/json")
            .header(wire::TOKEN, &self.token)
            .timeout(most)
            .body(body)
            .send()
            .await?;
        ensure!(
            answer.status() != StatusCode::NOT_ACCEPTABLE,
            "the main speaks another format"
        );
        let answer = answer.error_for_status()?;
        ensure!(
            answer
                .content_length()
                .is_none_or(|size| size <= MOST as u64),
            "too large"
        );
        Ok(answer.bytes().await?)
    }

    /// `has` is the state of the copy, for the answer of a change.
    pub(super) async fn pass(
        &self,
        mut parts: Parts,
        body: Bytes,
        has: Option<&wire::Has>,
    ) -> Result<Answered, StatusCode> {
        // Nobody knows what became of a request whose answer did not come.
        self.sent(&mut parts, body, has)
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)
    }

    async fn sent(
        &self,
        parts: &mut Parts,
        body: Bytes,
        has: Option<&wire::Has>,
    ) -> Result<Answered> {
        let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
        let upgrade = parts.headers.get(header::UPGRADE).cloned();
        let mut headers = HeaderMap::new();
        for (name, value) in &parts.headers {
            if !of_connection(name) && name != wire::TOKEN && name != wire::STATE {
                headers.append(name, value.clone());
            }
        }
        headers.insert(wire::TOKEN, self.token.clone());
        if let Some(has) = has {
            headers.insert(wire::STATE, serde_json::to_string(has)?.parse()?);
        }
        if let Some(to) = &upgrade {
            headers.insert(header::UPGRADE, to.clone());
            headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        }
        let mut request = self
            .client
            .request(parts.method.clone(), self.to(path)?)
            .headers(headers);
        if !body.is_empty() || !parts.method.is_safe() {
            request = request.body(body);
        }
        let mut answer = request.send().await?;
        if answer.status() == StatusCode::SWITCHING_PROTOCOLS {
            return joined(parts, answer);
        }
        let take = |answer: &mut reqwest::Response, name| answer.headers_mut().remove(name);
        let read = take(&mut answer, wire::READ).is_some();
        let size = take(&mut answer, wire::ANSWER);
        let size = size.and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
        let (mut head, body) = axum::http::Response::from(answer).into_parts();
        for name in [header::CONNECTION, header::TRANSFER_ENCODING] {
            head.headers.remove(name);
        }
        let Some(size) = size else {
            return Ok(Answered {
                answer: Response::from_parts(head, Body::new(body)),
                read,
                news: None,
            });
        };
        let all = axum::body::to_bytes(Body::new(body), 2 << 20).await?;
        ensure!(size <= all.len(), "cut answer");
        head.headers.insert(header::CONTENT_LENGTH, size.into());
        Ok(Answered {
            answer: Response::from_parts(head, all.slice(..size).into()),
            read,
            news: Some(all.slice(size..)),
        })
    }
}

/// From here on both sides speak another protocol with each other.
fn joined(parts: &mut Parts, answer: reqwest::Response) -> Result<Answered> {
    let here = parts
        .extensions
        .remove::<hyper::upgrade::OnUpgrade>()
        .context("no upgrade")?;
    let mut reply = StatusCode::SWITCHING_PROTOCOLS.into_response();
    *reply.headers_mut() = answer.headers().clone();
    tokio::spawn(async move {
        let (Ok(here), Ok(mut there)) = tokio::join!(here, answer.upgrade()) else {
            return;
        };
        let mut here = hyper_util::rt::TokioIo::new(here);
        let _ = tokio::io::copy_bidirectional(&mut here, &mut there).await;
    });
    Ok(Answered {
        answer: reply,
        read: false,
        news: None,
    })
}
