//! The only connection to the translator. One fixed address, no redirect, no
//! proxy, no repetition and no queue: a request that finds no room is refused.
use super::{Settings, answer::Events};
use anyhow::{Context, Result, ensure};
use axum::{
    body::{Body, Bytes},
    http::{HeaderValue, Method, StatusCode as Code, header},
};
use std::{
    io::Read,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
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

/// The addresses of the private network. Anything else, such as the public
/// record of the same name, must never see the text or the token.
pub(super) fn overlay(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64)
}

struct Private;
impl reqwest::dns::Resolve for Private {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|address| overlay(address.ip()))
                .collect();
            if found.is_empty() {
                return Err("the translator has no private address".into());
            }
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// `http://name:port` and nothing more.
pub(super) fn check(cfg: &Settings) -> Result<()> {
    let url = reqwest::Url::parse(&cfg.address).context("invalid translator address")?;
    let host = url.host_str().unwrap_or_default();
    ensure!(
        url.port()
            .is_some_and(|port| cfg.address == format!("http://{host}:{port}")),
        "invalid translator address"
    );
    let numeric = host.trim_matches(['[', ']']).parse::<IpAddr>().ok();
    let own = numeric == Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
    ensure!(
        own || numeric.is_none_or(overlay),
        "the translator needs a private address"
    );
    // Without the private network the default route would carry plain HTTP.
    let bound = (cfg.interface.as_deref()).is_some_and(|name| crate::id("interface", name).is_ok());
    ensure!(
        own != bound,
        "the translator needs the interface of the private network"
    );
    ensure!(
        cfg.token_file.is_absolute(),
        "invalid translator token file"
    );
    Ok(())
}

/// The reason names the file's fault, never its content.
fn token(path: &Path) -> Result<HeaderValue, &'static str> {
    let file = std::fs::File::open(path).map_err(|_| "the token file cannot be opened")?;
    let private = file
        .metadata()
        .is_ok_and(|about| about.is_file() && about.mode() & 0o037 == 0);
    if !private {
        return Err("the token file is not a private regular file");
    }
    let mut text = String::new();
    file.take(256)
        .read_to_string(&mut text)
        .map_err(|_| "the token file cannot be read")?;
    let token = text.strip_suffix('\n').unwrap_or(&text);
    let valid = (43..=128).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    match HeaderValue::from_str(&format!("Bearer {token}")) {
        Ok(mut value) if valid => {
            value.set_sensitive(true);
            Ok(value)
        }
        _ => Err("the token file holds no token"),
    }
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
    address: String,
    token: HeaderValue,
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
    /// The only one whose answer the page needs.
    Document,
    Small,
    /// Ends work there, so it also goes out during a pause.
    Leave,
}

impl Client {
    /// None without a usable token: translation is off and the service runs.
    pub(super) fn open(cfg: &Settings, stop: watch::Receiver<bool>) -> Result<Option<Self>> {
        check(cfg)?;
        let token = match token(&cfg.token_file) {
            Ok(token) => token,
            Err(why) => {
                eprintln!("translation is off: {why}");
                return Ok(None);
            }
        };
        let mut http = reqwest::Client::builder()
            .no_proxy()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .referer(false)
            .dns_resolver(Arc::new(Private))
            .connect_timeout(CONNECT)
            // Requests are rare. A kept connection would only be a stale one.
            .pool_max_idle_per_host(0);
        if let Some(name) = &cfg.interface {
            http = http.interface(name);
        }
        Ok(Some(Self(Arc::new(Inner {
            http: http.build()?,
            address: cfg.address.clone(),
            token,
            documents: Arc::new(Semaphore::new(DOCUMENTS)),
            streams: Arc::new(Semaphore::new(STREAMS)),
            small: Arc::new(Semaphore::new(SMALL)),
            health: Mutex::default(),
            stop,
        }))))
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
        (self
            .0
            .http
            .request(method, format!("{}{path}", self.0.address)))
        .header(header::AUTHORIZATION, self.0.token.clone())
        .header("x-torres-owner", owner)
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
    /// A 401 is none: the page would take it for the end of its own sign-in.
    async fn head(
        &self,
        method: Method,
        path: &str,
        owner: &str,
        body: Option<Vec<u8>>,
    ) -> Result<reqwest::Response, Code> {
        let mut request = self.request(method, &format!("/v1/translations{path}"), owner);
        if let Some(body) = body {
            request = request
                .header(header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        // The error can hold the address. Its kind is enough.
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
            Code::UNAUTHORIZED | Code::FORBIDDEN => {
                Err(self.fault("the translator refused the token", REFUSED))
            }
            Code::NOT_FOUND => Err(self.fault("the translator forgot a document", Code::NOT_FOUND)),
            Code::REQUEST_TIMEOUT | Code::TOO_MANY_REQUESTS => {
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
            if work != Work::Document {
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
