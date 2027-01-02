//! Timings of requests and of a page, on their way to a local OTLP collector.
//! Nothing here waits for the collector: a full queue or a dead collector
//! loses timings, never a request.
mod host;
mod page;
pub mod runtime;
mod ship;
mod work;

/// Types of the page's reports, generated from contract.tsp.
#[allow(dead_code)]
mod generated;

use axum::{
    Router,
    body::{Body, Bytes, HttpBody},
    extract::{MatchedPath, Request},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
};
use serde_json::{Map, Value, json};
use std::{
    io::Read,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex, atomic::Ordering},
    task::{Context, Poll},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub use host::Packed;
pub use work::{carry, carry_call};

/// What the current thread spent since it started: waiting for the database,
/// and holding it.
pub type Clock = fn() -> (Duration, Duration);

/// The largest report of a page.
pub const LIMIT: usize = 32 * 1024;
/// Where a page sends its report.
pub const PATH: &str = "/v1/timings";

#[derive(Clone)]
pub struct Timings {
    out: ship::Sender,
    clock: Clock,
    thread: Arc<Mutex<Thread>>,
}

/// Every request shares one thread. A beat that comes late tells how long
/// something held it, whatever that was.
struct Thread {
    beat: Instant,
    late: (Instant, Duration),
    /// Since the last sample.
    worst: Duration,
}
const BEAT: Duration = Duration::from_millis(100);

impl Thread {
    fn beat(&mut self) {
        let now = Instant::now();
        let late = now.duration_since(self.beat).saturating_sub(BEAT);
        if late > BEAT / 4 {
            self.late = (now, late);
            self.worst = self.worst.max(late);
        }
        self.beat = now;
    }
    /// The longest that a request read now can have waited for the thread.
    fn wait(&self) -> Duration {
        let now = Instant::now();
        let running = now.duration_since(self.beat).saturating_sub(BEAT);
        let (end, late) = self.late;
        if running.is_zero() && now.duration_since(end) < BEAT / 2 {
            return late;
        }
        running
    }
}

/// When the headers of a report were here. Its body takes longer on a slow line,
/// and the page counts to this moment.
#[derive(Clone, Copy)]
pub struct Arrived(u64);

pub(crate) struct Row {
    pub service: &'static str,
    pub event: &'static str,
    pub at_ms: u64,
    pub trace: Option<String>,
    pub span: Option<String>,
    pub bad: bool,
    pub attributes: Map<String, Value>,
}

fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Longer than any ID, route or word that belongs in a record.
const TEXT: usize = 160;

impl Row {
    /// Nothing in a row is longer than it has to be, whoever filled it.
    fn bounded(mut self) -> Self {
        self.trace = self.trace.filter(|id| hex(id, 32));
        self.span = self.span.filter(|id| hex(id, 16));
        self.attributes.retain(|name, _| name.len() <= TEXT);
        for value in self.attributes.values_mut() {
            if value.as_str().is_some_and(|text| text.len() > TEXT)
                || value.is_object()
                || value.is_array()
            {
                *value = json!("too_long");
            }
        }
        self
    }
    /// About its size in memory.
    fn size(&self) -> usize {
        let texts = self.attributes.iter();
        let texts = texts.map(|(name, value)| 96 + name.len() + value.as_str().map_or(0, str::len));
        256 + texts.sum::<usize>()
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_millis() as u64)
}

pub(crate) fn hex(text: &str, length: usize) -> bool {
    text.len() == length
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The two IDs of a `traceparent` header. Any other content is ignored.
fn parent(headers: &HeaderMap) -> (Option<String>, Option<String>) {
    let found = headers
        .get("traceparent")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            let mut parts = v.split('-');
            let (version, trace, span) = (parts.next()?, parts.next()?, parts.next()?);
            (version == "00" && hex(trace, 32) && hex(span, 16))
                .then(|| (trace.to_owned(), span.to_owned()))
        });
    found.map_or((None, None), |(trace, span)| (Some(trace), Some(span)))
}

/// By which place near the person a request came. Absent for one that came
/// straight. Anybody can send the header; it only sorts records.
fn way(headers: &HeaderMap) -> Option<&'static str> {
    (headers.get("matrix-place")?.as_bytes() == b"gz").then_some("gz")
}

/// How the route of a request is named in a record. Accounts are mounted under
/// their own names, and the files of the page are routes too. Any other route
/// is a template already. A test of the service goes through all of them.
pub fn recorded(route: &str) -> String {
    let known = matches!(
        route,
        "/" | "/version" | "/healthz" | "/sw.js" | "/device-proof.js"
    );
    if route.starts_with("/v1/account/") {
        "/v1/account/{scope}".into()
    } else if let Some(rest) = route.strip_prefix("/accounts/") {
        let below = rest.rfind("/v1/").map_or("", |at| &rest[at..]);
        format!("/accounts/{{scope}}{below}")
    } else if known
        || ["/v1/", "/auth/", "/api/"]
            .iter()
            .any(|p| route.starts_with(p))
    {
        route.into()
    } else {
        "file".into()
    }
}

/// A method is free text of anybody who reaches the port.
fn method(of: &Method) -> &'static str {
    match *of {
        Method::GET => "GET",
        Method::HEAD => "HEAD",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::PATCH => "PATCH",
        Method::DELETE => "DELETE",
        Method::OPTIONS => "OPTIONS",
        _ => "other",
    }
}

impl Timings {
    /// `socket` is the OTLP/HTTP socket of the collector. It may be absent.
    pub fn start(socket: PathBuf, clock: Clock) -> Self {
        let now = Instant::now();
        let thread = Arc::new(Mutex::new(Thread {
            beat: now,
            late: (now, Duration::ZERO),
            worst: Duration::ZERO,
        }));
        let beaten = Arc::downgrade(&thread);
        tokio::spawn(async move {
            while let Some(thread) = beaten.upgrade() {
                lock(&thread).beat();
                drop(thread);
                tokio::time::sleep(BEAT).await;
            }
        });
        Self {
            out: ship::start(socket),
            clock,
            thread,
        }
    }

    /// A call of the ledger that waited or held it longer than it may.
    pub fn ledger(&self, place: &str, writes: bool, waited: Duration, held: Duration) {
        let mut attributes = Map::new();
        attributes.insert("code.location".into(), json!(place));
        attributes.insert("writes".into(), json!(writes));
        attributes.insert("db_wait_ms".into(), ms(waited));
        attributes.insert("db_ms".into(), ms(held));
        self.out.put(Row {
            service: "matrix-next",
            event: "ledger.over_limit",
            at_ms: now_ms(),
            trace: None,
            span: None,
            bad: true,
            attributes,
        });
    }

    /// Take over a report of a signed-in page, which began to arrive at `arrived`.
    pub fn report(&self, arrived: Option<Arrived>, headers: &HeaderMap, body: &[u8]) -> StatusCode {
        let now = arrived.map_or_else(now_ms, |Arrived(at)| at);
        match headers.get(header::CONTENT_ENCODING).map(|v| v.as_bytes()) {
            None => page::take(&self.out, now, way(headers), body),
            Some(b"gzip") => {
                // No further than one byte past the limit, whatever it claims.
                let mut whole = Vec::new();
                let mut plain = flate2::read::GzDecoder::new(body).take(LIMIT as u64 + 1);
                match plain.read_to_end(&mut whole) {
                    Ok(_) => page::take(&self.out, now, way(headers), &whole),
                    Err(_) => StatusCode::BAD_REQUEST,
                }
            }
            Some(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        }
    }

    /// Measure every request of `app`, from its headers to its last byte.
    pub fn watch(&self, app: Router) -> Router {
        let timings = self.clone();
        app.layer(middleware::from_fn(
            move |mut request: Request, next: Next| {
                let route = request.extensions().get::<MatchedPath>();
                let quiet = route.is_some_and(|r| matches!(r.as_str(), PATH | "/healthz"));
                let route = recorded(route.map_or("", MatchedPath::as_str));
                let timings = timings.clone();
                if quiet {
                    request.extensions_mut().insert(Arrived(now_ms()));
                }
                async move {
                    if quiet {
                        return next.run(request).await;
                    }
                    let work = Arc::new(work::Work::default());
                    let (trace, span) = parent(request.headers());
                    let head = request.method() == Method::HEAD;
                    let way = way(request.headers());
                    let mut open = Open {
                        out: timings.out.clone(),
                        route,
                        method: method(request.method()),
                        way,
                        trace,
                        span,
                        at_ms: now_ms(),
                        since: Instant::now(),
                        thread_wait: lock(&timings.thread).wait(),
                        first: None,
                        status: None,
                        packed: None,
                        bytes: 0,
                        work: work.clone(),
                        outcome: "aborted",
                    };
                    let response = runtime::TRACE
                        .scope(
                            open.trace.clone(),
                            work::measured(work, timings.clock, next.run(request)),
                        )
                        .await;
                    open.first = Some(open.since.elapsed());
                    open.status = Some(response.status());
                    open.packed = response.extensions().get().copied();
                    // A stream behind an announced length ends without being asked again.
                    let announced = response.headers().get(header::CONTENT_LENGTH);
                    let announced = announced.and_then(|v| v.to_str().ok()?.parse().ok());
                    let empty = head
                        || matches!(
                            response.status(),
                            StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
                        );
                    response.map(|body| {
                        let length = body.size_hint().exact().or(announced);
                        if empty || body.is_end_stream() || length == Some(0) {
                            open.outcome = "ok";
                        }
                        Body::new(Counted {
                            inner: body,
                            length,
                            open,
                        })
                    })
                }
            },
        ))
    }
}

/// One request. It is reported when dropped, so also when its client leaves.
struct Open {
    out: ship::Sender,
    route: String,
    method: &'static str,
    way: Option<&'static str>,
    trace: Option<String>,
    span: Option<String>,
    at_ms: u64,
    since: Instant,
    /// At most this long before `since`, while the thread was taken.
    thread_wait: Duration,
    first: Option<Duration>,
    status: Option<StatusCode>,
    packed: Option<Packed>,
    bytes: u64,
    work: Arc<work::Work>,
    outcome: &'static str,
}

fn ms(time: Duration) -> Value {
    json!((time.as_micros() as f64) / 1000.0)
}

impl Drop for Open {
    fn drop(&mut self) {
        let spent =
            |n: &std::sync::atomic::AtomicU64| ms(Duration::from_nanos(n.load(Ordering::Relaxed)));
        let mut attributes = Map::new();
        attributes.insert("http.route".into(), json!(self.route));
        attributes.insert("http.request.method".into(), json!(self.method));
        attributes.insert("outcome".into(), json!(self.outcome));
        if let Some(way) = self.way {
            attributes.insert("way".into(), json!(way));
        }
        attributes.insert("duration_ms".into(), ms(self.since.elapsed()));
        attributes.insert("bytes".into(), json!(self.bytes));
        attributes.insert("thread_wait_ms".into(), ms(self.thread_wait));
        attributes.insert("db_wait_ms".into(), spent(&self.work.wait));
        attributes.insert("db_ms".into(), spent(&self.work.held));
        attributes.insert("busy_ms".into(), spent(&self.work.busy));
        attributes.insert("pool_wait_ms".into(), spent(&self.work.pool));
        if let Some(packed) = self.packed {
            attributes.insert("raw_bytes".into(), json!(packed.raw));
            attributes.insert("pack_ms".into(), ms(packed.took));
        }
        if let Some(first) = self.first {
            attributes.insert("first_byte_ms".into(), ms(first));
        }
        if let Some(status) = self.status {
            attributes.insert("http.response.status_code".into(), json!(status.as_u16()));
        }
        self.out.put(Row {
            service: "matrix-next",
            event: "http.server.request",
            at_ms: self.at_ms,
            trace: self.trace.take(),
            span: self.span.take(),
            bad: self.status.is_some_and(|s| s.is_server_error()),
            attributes,
        });
    }
}

/// The body unchanged, also in its length and its end.
struct Counted {
    inner: Body,
    length: Option<u64>,
    open: Open,
}

impl HttpBody for Counted {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, axum::Error>>> {
        let polled = Pin::new(&mut self.inner).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                self.open.bytes += frame.data_ref().map_or(0, |data| data.len() as u64);
                // A server may stop asking once the announced length is out.
                if self.length == Some(self.open.bytes) || self.inner.is_end_stream() {
                    self.open.outcome = "ok";
                }
            }
            Poll::Ready(Some(Err(_))) => self.open.outcome = "failed",
            Poll::Ready(None) => self.open.outcome = "ok",
            Poll::Pending => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests;
