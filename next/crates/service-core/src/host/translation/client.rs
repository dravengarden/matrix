//! The only connection to the translator beside this service. One socket, no
//! redirect, no proxy, no repetition and no queue: a request that finds no room
//! is refused.
use super::{Settings, answer::Events};
use anyhow::{Result, ensure};
use aside::Mutex;
use axum::{
    body::{Body, Bytes},
    http::{Method, StatusCode as Code, header},
};
use std::{
    sync::{Arc, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    time::{Instant, timeout, timeout_at},
};

const CONNECT: Duration = Duration::from_secs(3);
/// For a whole answer, and for a stream to begin.
const ANSWER: Duration = Duration::from_secs(15);
/// An erase answers only once the text is gone from the file.
const ERASE: Duration = Duration::from_secs(60);
const ANSWER_LIMIT: usize = 8 * 1024 * 1024;
/// The translator writes something every 15 seconds.
const SILENCE: Duration = Duration::from_secs(35);
const LIFETIME: Duration = Duration::from_secs(15 * 60);
const LOOK: Duration = Duration::from_secs(15);
const DOCUMENTS: usize = 2;
const STREAMS: usize = 8;
const SMALL: usize = 8;

/// So many failures over at least this time start a pause.
const FAULTS: u32 = 5;
const LASTING: Duration = Duration::from_secs(20);
const FORGOTTEN: Duration = Duration::from_secs(120);
const PAUSE: Duration = Duration::from_secs(60);

/// The page reads this as final and stops asking until the person does.
const REFUSED: Code = Code::CONFLICT;

/// The host in every request. The socket decides where they go.
const NAME: &str = "http://translator";

/// A socket by its full path, and a host such as `api.openai.com`.
pub(super) fn check(cfg: &Settings) -> Result<()> {
    // The system takes no longer path for a socket.
    ensure!(
        cfg.socket.is_absolute() && cfg.socket.as_os_str().len() <= 107,
        "invalid translator socket"
    );
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-:".contains(&b);
    ensure!(
        (1..=128).contains(&cfg.destination.len())
            && cfg
                .destination
                .starts_with(|c: char| c.is_ascii_alphanumeric())
            && cfg.destination.bytes().all(plain),
        "invalid translator destination"
    );
    Ok(())
}

#[derive(Default)]
struct Health {
    first: Option<Instant>,
    last: Option<Instant>,
    faults: u32,
    pause: Option<Instant>,
    said: Option<&'static str>,
}
impl Health {
    fn paused(&self) -> bool {
        self.pause.is_some_and(|until| Instant::now() < until)
    }
    fn fault(&mut self, what: &'static str) {
        let now = Instant::now();
        if self.said != Some(what) {
            self.said = Some(what);
            eprintln!("translation: {what}");
        }
        let first = match self.first {
            Some(first) if now - first < FORGOTTEN => first,
            _ => {
                self.faults = 0;
                now
            }
        };
        self.first = Some(first);
        self.last = Some(now);
        self.faults += 1;
        if self.faults >= FAULTS && now - first >= LASTING {
            self.first = None;
            self.pause = Some(now + PAUSE);
        }
    }
    /// A stream lives. Small requests that fail beside it still count.
    fn alive(&mut self) {
        if self.last.is_none_or(|last| last.elapsed() > LOOK) {
            self.first = None;
            self.said = None;
        }
    }
}

struct Inner {
    http: reqwest::Client,
    destination: String,
    documents: Arc<Semaphore>,
    streams: Arc<Semaphore>,
    small: Arc<Semaphore>,
    health: Mutex<Health>,
    stop: watch::Receiver<bool>,
}
#[derive(Clone)]
pub(super) struct Client(Arc<Inner>);

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Work {
    Document,
    Usage,
    Small,
    /// Ends work there, so it also goes out during a pause.
    Leave,
}

impl Client {
    pub(super) fn open(cfg: &Settings, stop: watch::Receiver<bool>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .unix_socket(cfg.socket.as_path())
            .connect_timeout(CONNECT)
            // Requests are rare. A kept connection would only be a stale one.
            .pool_max_idle_per_host(0)
            .build()?;
        Ok(Self(Arc::new(Inner {
            http,
            destination: cfg.destination.clone(),
            documents: Arc::new(Semaphore::new(DOCUMENTS)),
            streams: Arc::new(Semaphore::new(STREAMS)),
            small: Arc::new(Semaphore::new(SMALL)),
            health: Mutex::default(),
            stop,
        })))
    }

    #[cfg(test)]
    pub(super) fn streams_left(&self) -> usize {
        self.0.streams.available_permits()
    }
    fn health(&self) -> MutexGuard<'_, Health> {
        self.0.health.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn fault(&self, what: &'static str, code: Code) -> Code {
        self.health().fault(what);
        code
    }
    pub(super) fn unreadable(&self) -> Code {
        self.fault("an answer was unreadable", Code::BAD_GATEWAY)
    }
    fn room(&self, room: &Arc<Semaphore>, always: bool) -> Result<OwnedSemaphorePermit, Code> {
        if !always && self.health().paused() {
            return Err(REFUSED);
        }
        (room.clone().try_acquire_owned()).map_err(|_| Code::TOO_MANY_REQUESTS)
    }

    fn request(&self, method: Method, path: &str, owner: &str) -> reqwest::RequestBuilder {
        (self.0.http.request(method, format!("{NAME}{path}")))
            .header("x-torres-owner", owner)
            // It refuses a text that it would send anywhere else.
            .header("x-destination", &self.0.destination)
    }

    /// True once everything of this library is gone there. Only a 204 says so.
    /// It may be asked again at any time.
    pub(super) async fn erase(&self, owner: &str, library: &str) -> bool {
        let path = format!("/v1/documents?library={library}");
        let mut stop = self.0.stop.clone();
        tokio::select! {
            biased;
            _ = stop.wait_for(|stopping| *stopping) => false,
            reply = timeout(ERASE, self.request(Method::DELETE, &path, owner).send()) =>
                matches!(reply, Ok(Ok(reply)) if reply.status() == Code::NO_CONTENT),
        }
    }

    /// The head of an answer. Every refusal is one that the page understands.
    async fn head(
        &self,
        method: Method,
        path: &str,
        owner: &str,
        body: Option<Vec<u8>>,
    ) -> Result<reqwest::Response, Code> {
        let mut request = self.request(method, path, owner);
        if let Some(body) = body {
            request = request
                .header(header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        let reply = request.send().await.map_err(|error| {
            let what = if error.is_connect() {
                "no connection to the translator"
            } else {
                "the translator broke off"
            };
            self.fault(what, Code::SERVICE_UNAVAILABLE)
        })?;
        match reply.status() {
            code if code.is_success() => Ok(reply),
            Code::FORBIDDEN => {
                Err(self.fault("the translator sends text to another destination", REFUSED))
            }
            Code::NOT_FOUND => Err(self.fault("the translator forgot a document", Code::NOT_FOUND)),
            // Both are about one document. Translation goes on for the others.
            Code::TOO_MANY_REQUESTS => Err(Code::TOO_MANY_REQUESTS),
            Code::PAYLOAD_TOO_LARGE => Err(Code::PAYLOAD_TOO_LARGE),
            Code::REQUEST_TIMEOUT => {
                Err(self.fault("the translator is busy", Code::TOO_MANY_REQUESTS))
            }
            code if code.is_client_error() => Err(Code::UNPROCESSABLE_ENTITY),
            code if code.is_redirection() => {
                Err(self.fault("the translator sent a redirect", Code::BAD_GATEWAY))
            }
            _ => Err(self.fault("the translator failed", Code::SERVICE_UNAVAILABLE)),
        }
    }

    /// Ends at the deadline or with the service, whichever comes first, so a
    /// slow translator cannot hold up a restart.
    async fn limited<T>(&self, work: impl Future<Output = Result<T, Code>>) -> Result<T, Code> {
        let deadline = Instant::now() + ANSWER;
        let mut stop = self.0.stop.clone();
        tokio::select! {
            biased;
            _ = stop.wait_for(|stopping| *stopping) => Err(Code::SERVICE_UNAVAILABLE),
            done = timeout_at(deadline, work) => done.unwrap_or_else(|_| {
                Err(self.fault("the translator is too slow", Code::SERVICE_UNAVAILABLE))
            }),
        }
    }

    pub(super) async fn ask(
        &self,
        work: Work,
        method: Method,
        path: &str,
        owner: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, Code> {
        let place = if work == Work::Document {
            &self.0.documents
        } else {
            &self.0.small
        };
        let _room = self.room(place, work == Work::Leave)?;
        self.limited(async {
            let mut reply = self.head(method, path, owner, body).await?;
            let mut bytes = Vec::new();
            if !matches!(work, Work::Document | Work::Usage) {
                return Ok(bytes);
            }
            while let Some(chunk) = (reply.chunk().await)
                .map_err(|_| self.fault("the translator broke off", Code::SERVICE_UNAVAILABLE))?
            {
                if bytes.len() + chunk.len() > ANSWER_LIMIT {
                    return Err(self.fault("an answer was too large", Code::BAD_GATEWAY));
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        })
        .await
    }

    /// A task reads the stream, so neither a page that takes nothing nor a
    /// translator that sends nothing can hold its place longer than the limits.
    pub(super) async fn stream(
        &self,
        path: &str,
        owner: &str,
        wanted: impl Fn() -> bool + Send + 'static,
    ) -> Result<Body, Code> {
        let room = self.room(&self.0.streams, false)?;
        let begun = Instant::now();
        let reply = self
            .limited(self.head(Method::GET, path, owner, None))
            .await?;
        if !(reply.headers().get(header::CONTENT_TYPE))
            .is_some_and(|kind| kind.as_bytes().starts_with(b"text/event-stream"))
        {
            return Err(self.unreadable());
        }
        let (tx, rx) = mpsc::channel(1);
        let client = self.clone();
        tokio::spawn(async move {
            let _room = room;
            let mut stop = client.0.stop.clone();
            let fault = tokio::select! {
                biased;
                _ = stop.wait_for(|stopping| *stopping) => None,
                () = tx.closed() => None,
                () = tokio::time::sleep(LIFETIME) => None,
                () = client.unwanted(wanted) => None,
                fault = pump(reply, &tx) => fault,
            };
            // An old stream may end: the translator restarts, too.
            if let Some(fault) = fault
                && (fault != ENDED || begun.elapsed() < SILENCE)
            {
                client.health().fault(fault);
            }
        });
        Ok(Body::from_stream(futures_util::stream::unfold(
            rx,
            |mut rx| async move { rx.recv().await.map(|event| (event, rx)) },
        )))
    }

    /// Ends when the person turned translation off or a pause began.
    async fn unwanted(&self, wanted: impl Fn() -> bool) {
        loop {
            tokio::time::sleep(LOOK).await;
            if !wanted() || self.health().paused() {
                return;
            }
            self.health().alive();
        }
    }
}

const ENDED: &str = "a stream ended early";

/// The translator's fault that ended the stream, or None when the page takes
/// nothing. The page connects again by itself.
async fn pump(
    mut reply: reqwest::Response,
    tx: &mpsc::Sender<Result<Bytes, std::convert::Infallible>>,
) -> Option<&'static str> {
    let mut events = Events::default();
    loop {
        match timeout(SILENCE, reply.chunk()).await {
            Err(_) => return Some("a stream fell silent"),
            Ok(Ok(Some(chunk))) => events.push(&chunk),
            Ok(_) => return Some(ENDED),
        }
        loop {
            let event = match events.next() {
                Ok(None) => break,
                Ok(Some(event)) => event,
                Err(_) => return Some("a stream was unreadable"),
            };
            let sent = timeout(SILENCE, tx.send(Ok(event.into()))).await;
            if !matches!(sent, Ok(Ok(()))) {
                return None;
            }
        }
    }
}
