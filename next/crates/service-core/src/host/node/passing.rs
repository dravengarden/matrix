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
use futures_util::{Stream, StreamExt, stream};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

/// A larger answer is none of the main's.
const MOST: usize = 64 << 20;

#[derive(Clone)]
pub(super) struct Way {
    client: reqwest::Client,
    main: reqwest::Url,
    token: HeaderValue,
    name: HeaderValue,
    /// The main does not take this host for a node.
    refused: Arc<AtomicBool>,
    /// The same on the disk, so that a start without the main knows it.
    mark: PathBuf,
    /// So many questions of a comparison are on the way at once.
    at_once: Arc<AtomicUsize>,
}

/// The line is long, so one question after the other would take for ever.
const AT_ONCE: usize = 8;
/// An answer that says nothing more for so long is cut. How long all of it
/// takes does not matter: on a bad evening that is long.
const SILENT: Duration = Duration::from_secs(45);

/// Everything until the end, as long as something comes.
async fn gathered(parts: impl Stream<Item = reqwest::Result<Bytes>>) -> Result<Bytes> {
    let mut parts = std::pin::pin!(parts);
    let mut all = Vec::new();
    while let Some(part) = (clock::timeout(SILENT, parts.next()).await)
        .context("the main fell silent")?
        .transpose()?
    {
        ensure!(all.len() + part.len() <= MOST, "too large");
        all.extend_from_slice(&part);
    }
    Ok(all.into())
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
    pub(super) fn new(to: &Main, name: &str, directory: &Path) -> Result<Self> {
        let mark = directory.join("refused");
        let main: reqwest::Url = to.main.parse()?;
        ensure!(
            main.scheme() == "http" && main.path() == "/",
            "the way to the main is plain HTTP to this host"
        );
        let token = std::fs::read_to_string(&to.credential).context("credential of the node")?;
        let mut token = HeaderValue::from_str(token.trim())?;
        token.set_sensitive(true);
        Ok(Self {
            client: net::client(Some(Duration::from_secs(4)))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .tcp_keepalive(Duration::from_secs(15))
                .build()?,
            main,
            token,
            name: HeaderValue::from_str(name)?,
            refused: Arc::new(mark.try_exists()?.into()),
            mark,
            at_once: Arc::new(AtomicUsize::new(AT_ONCE)),
        })
    }

    fn to(&self, path: &str) -> Result<reqwest::Url> {
        // Joined as text: a path such as `//x` must not name another host.
        Ok(format!("{}{path}", self.main.as_str().trim_end_matches('/')).parse()?)
    }

    pub(super) fn refused(&self) -> bool {
        self.refused.load(Ordering::SeqCst)
    }

    /// The main took this host for a node, and its state is of the same ledger.
    pub(super) async fn accepted(&self) {
        if self.refused() && self.marked(|mark| std::fs::remove_file(mark)).await {
            self.refused.store(false, Ordering::SeqCst);
        }
    }

    async fn marked(&self, change: fn(&Path) -> std::io::Result<()>) -> bool {
        let mark = self.mark.clone();
        let done = tasks::blocking(move || match change(&mark) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("the refusal of this node on the disk: {e}");
                false
            }
            _ => true,
        });
        done.await.unwrap_or(false)
    }

    pub(super) fn at_once(&self) -> usize {
        self.at_once.load(Ordering::SeqCst)
    }

    /// Fewer after a failure, so that on a bad line at least one comes through.
    pub(super) fn went(&self, well: bool) {
        let now = self.at_once();
        let then = if well { now * 2 } else { now / 2 };
        self.at_once.store(then.clamp(1, AT_ONCE), Ordering::SeqCst);
    }

    /// A question of the node itself. The answer begins within `begins`.
    pub(super) async fn ask(&self, path: &str, body: Vec<u8>, begins: Duration) -> Result<Bytes> {
        self.asked(path, body, begins, true).await
    }

    /// The same without which the copy is still good. An older main does not
    /// know the question, and that says nothing about this node.
    pub(super) async fn asks(&self, path: &str, body: Vec<u8>, begins: Duration) -> Result<Bytes> {
        self.asked(path, body, begins, false).await
    }

    async fn asked(
        &self,
        path: &str,
        body: Vec<u8>,
        begins: Duration,
        counts: bool,
    ) -> Result<Bytes> {
        let answer = self
            .client
            .post(self.to(path)?)
            .header(header::HOST, &self.name)
            .header(header::CONTENT_TYPE, "application/json")
            .header(wire::TOKEN, &self.token)
            .body(body)
            .send();
        let answer = (clock::timeout(begins, answer).await).context("no answer in time")??;
        let refused = matches!(
            answer.status(),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        );
        if refused && counts && !self.refused.swap(true, Ordering::SeqCst) {
            self.marked(|mark| std::fs::File::create(mark)?.sync_all())
                .await;
        }
        ensure!(
            !refused,
            "the main does not take this host for a node: nothing is read from the copy"
        );
        ensure!(
            answer.status() != StatusCode::NOT_ACCEPTABLE,
            "the main speaks another format"
        );
        answer.error_for_status_ref()?;
        gathered(stream::try_unfold(answer, |mut answer| async move {
            Ok(answer.chunk().await?.map(|part| (part, answer)))
        }))
        .await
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
    tasks::spawn(async move {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_answer_is_whole_and_a_silent_one_is_cut() {
        tasks::run(|sim| async move {
            let test = async {
                let part = Bytes::from_static(&[7; 1000]);
                let says = async |pause: u64, parts: usize| {
                    gathered(stream::iter(0..parts).then(|_| async {
                        clock::sleep(Duration::from_secs(pause)).await;
                        Ok(part.clone())
                    }))
                    .await
                };
                // Ten minutes, and never silent for long.
                assert_eq!(says(20, 30).await.expect("whole").len(), 30_000);
                assert!(says(50, 3).await.is_err());
            };
            let time = async { while sim.next().await {} };
            tokio::join!(test, time);
        });
    }
}
