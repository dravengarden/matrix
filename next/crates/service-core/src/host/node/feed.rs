//! The main's side. What a node gets is made here, for whoever asks, and only
//! the rows are kept: one set for all nodes, with the number of their change.
//!
//! The ledger is read through its own readers after the commit, never on the
//! network thread, and nothing is packed while a reading is open.
use super::{
    super::{access, now},
    check,
    wire::{
        self, FORMAT, Has, Head, LEDGER, Message, Packed, Part, Question, Rows, SQLITE, Told, What,
    },
};
use crate::join::Joined;
use anyhow::{Context, Result};
use aside::Mutex;
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::post,
};
use clock::Instant;
use ledger::{
    Journal,
    copy::{Answer, Feed as Pages, Increment},
};
use signin::SignIn;
use std::{
    collections::HashMap,
    sync::{Arc, MutexGuard, TryLockError},
    time::Duration,
};
use tokio::sync::watch;

/// A node hears at least so often that nothing is new, and then knows how old
/// its state is.
const BEAT: Duration = Duration::from_secs(5);
/// Changes within this time go together.
const TOGETHER: Duration = Duration::from_millis(50);
/// What the answer of a command may wait for, and bring.
const WITH_ANSWER: Duration = Duration::from_millis(60);
const BYTES_WITH_ANSWER: usize = 24 << 10;
/// A whole round over all rows, for what changed without a notice.
const ROUND: Duration = Duration::from_secs(60);

pub(in crate::host) struct Feed {
    mark: String,
    began: u64,
    service: Joined,
    auth: SignIn,
    person: String,
    pages: Pages,
    /// The same reads as the page has, for `check`.
    reads: Router,
    rows: Mutex<Known>,
    stop: watch::Receiver<bool>,
}

#[derive(Default)]
struct Known {
    /// Each row with the number of its last change. None when it is gone.
    rows: HashMap<String, (Option<Arc<str>>, u64)>,
    /// Every notice up to this number is in the rows.
    settled: u64,
    /// All rows were read once.
    whole: bool,
}

impl Known {
    /// Whether it is another value.
    fn put(&mut self, key: String, value: Option<String>, order: u64) -> bool {
        let old = self.rows.get(&key);
        let other = old.and_then(|(value, _)| value.as_deref()) != value.as_deref();
        if other {
            self.rows.insert(key, (value.map(Into::into), order));
        }
        other
    }
}

impl Feed {
    pub(in crate::host) fn start(
        journal: &Journal,
        service: Joined,
        auth: SignIn,
        person: String,
        stop: watch::Receiver<bool>,
    ) -> Result<Arc<Self>> {
        service.notices.remember();
        let feed = Arc::new(Self {
            began: service.notices.next(),
            mark: service.restore_mark()?,
            pages: journal.feed()?,
            reads: crate::http::commands(service.clone()).merge(service.clone().read_routes()),
            service,
            auth,
            person,
            rows: Mutex::default(),
            stop: stop.clone(),
        });
        let (look, mut ends) = (feed.clone().look(), stop);
        tasks::spawn(async move {
            tokio::select! {
                _ = ends.changed() => {}
                () = look => {}
            }
        });
        Ok(feed)
    }

    fn rows(&self) -> MutexGuard<'_, Known> {
        self.rows.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn row(&self, session: &str) -> Option<String> {
        // A session that cannot be read here is for the main to show.
        let row = self.service.fact(&self.person, session).ok()??;
        String::from_utf8(row).ok()
    }

    /// One session after the other. Slowly, but fast at the start and after a
    /// change that can concern all of them, such as an account on hold.
    async fn look(self: Arc<Self>) {
        let mut since = 0;
        'rounds: loop {
            let notices = &self.service.notices;
            let whole = self.rows().whole;
            let fast = !whole || notices.general(since);
            since = notices.next();
            let feed = self.clone();
            let all = tasks::blocking(move || feed.service.sessions()).await;
            let Ok(Ok(all)) = all else {
                clock::sleep(Duration::from_secs(1)).await;
                continue;
            };
            let pause = ROUND / u32::try_from(all.len()).unwrap_or(u32::MAX).max(1);
            for session in all {
                let feed = self.clone();
                let _ = tasks::blocking(move || {
                    let mut known = feed.rows();
                    let order = feed.service.notices.next();
                    let row = feed.row(&session);
                    let other = known.put(format!("s/{session}"), row, order);
                    drop(known);
                    // Nobody had told it. A page at a node has to read it again.
                    if other && whole {
                        feed.service.notices.send(session);
                    }
                })
                .await;
                if fast {
                    clock::sleep(Duration::from_millis(1)).await;
                    continue;
                }
                tokio::select! {
                    () = notices.told_general(since) => continue 'rounds,
                    () = clock::sleep(pause) => {}
                }
            }
            self.rows().whole = true;
            if fast {
                clock::sleep(Duration::from_secs(1)).await;
            } else {
                // Also without any session.
                clock::sleep(TOGETHER).await;
            }
        }
    }

    /// The rows of all that was told until now, and who is signed in.
    fn settle(&self, known: &mut Known) -> Result<(u64, Vec<(String, u64)>)> {
        // First the number: what changes from here on gets a later one.
        let (order, changed) = self.service.notices.changed(known.settled);
        for (session, _) in changed.iter().filter(|(s, _)| !s.is_empty()) {
            let row = self.row(session);
            known.put(format!("s/{session}"), row, order);
        }
        let mut here: HashMap<_, _> = (self.auth.grants()?.into_iter())
            .map(|(name, text)| (format!("p/{name}"), text))
            .collect();
        let gone: Vec<String> = (known.rows.iter())
            .filter(|(key, (value, _))| {
                key.starts_with("p/") && value.is_some() && !here.contains_key(*key)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in gone {
            known.put(key, None, order);
        }
        for (key, text) in here.drain() {
            known.put(key, Some(text), order);
        }
        known.settled = order;
        Ok((order, changed))
    }

    /// Everything after the state that a node has. None when that takes longer
    /// than `most`.
    fn message(&self, has: &Has, most: Option<Duration>) -> Result<Option<Message>> {
        let until = most.map(|most| Instant::now() + most);
        let mut known = match until {
            None => self.rows(),
            Some(until) => loop {
                match self.rows.try_lock() {
                    Ok(known) => break known,
                    Err(TryLockError::Poisoned(known)) => break known.into_inner(),
                    Err(TryLockError::WouldBlock) if Instant::now() < until => {
                        clock::block(Duration::from_millis(1));
                    }
                    Err(TryLockError::WouldBlock) => return Ok(None),
                }
            },
        };
        let (order, _) = self.settle(&mut known)?;
        let (_, changed) = self.service.notices.changed(has.order);
        let changed = changed.into_iter().filter(|(_, at)| *at <= order).collect();
        let packed = if !known.whole {
            Err(Rows::Later)
        } else if let Some(list) = &has.rows {
            let theirs = wire::unsums(list)?;
            let mut places: HashMap<u64, u32> = theirs.iter().copied().zip(0..).collect();
            let mut rows = Vec::new();
            for (key, (value, _)) in &known.rows {
                let Some(value) = value else { continue };
                if places.remove(&wire::sum(key, value.as_bytes())).is_none() {
                    rows.push((key.clone(), Some(value.to_string())));
                }
            }
            let gone = places.into_values().collect();
            Ok(Packed { rows, gone })
        } else if has.order < self.began {
            Err(Rows::Compare)
        } else {
            let new = known.rows.iter().filter(|(_, (_, at))| *at > has.order);
            let rows = new.map(|(key, (value, _))| (key.clone(), value.as_deref().map(Into::into)));
            Ok(Packed {
                rows: rows.collect(),
                gone: Vec::new(),
            })
        };
        drop(known);
        let (rows, packed) = match packed {
            Err(why) => (why, Vec::new()),
            Ok(all) if all.rows.is_empty() && all.gone.is_empty() => (Rows::Here(0), Vec::new()),
            Ok(all) => {
                let packed = wire::pack(&all)?;
                (Rows::Here(packed.len().try_into()?), packed)
            }
        };
        let position = has.ledger().context("another format")?;
        let answer = match until {
            None => self.pages.after(position.at, position.plain)?,
            Some(until) => {
                let left = until.saturating_duration_since(Instant::now());
                let Some(answer) = self.pages.after_now(position.at, left)? else {
                    return Ok(None);
                };
                answer
            }
        };
        let (what, ledger) = match answer {
            Answer::Nothing if position.plain => {
                // The node still needs the size and the sum of that state.
                let parts = self.pages.parts(&[])?;
                match parts.at == position.at {
                    true => here(&parts.pages)?,
                    false => (What::Compare, Vec::new()),
                }
            }
            Answer::Nothing => (What::Nothing, Vec::new()),
            Answer::All(increment) => here(&increment)?,
            Answer::Many { .. } | Answer::Unknown => (What::Compare, Vec::new()),
        };
        Ok(Some(Message {
            head: Head {
                format: FORMAT,
                mark: self.mark.clone(),
                order,
                since: has.order,
                rows,
                changed,
                stores: vec![Part {
                    id: LEDGER.into(),
                    kind: SQLITE.into(),
                    what,
                }],
            },
            rows: packed,
            ledger,
        }))
    }

    /// The answer to a request that changed something, and behind it what the
    /// node lacks. The answer never waits long for that, and is whole without.
    async fn with_changes(self: Arc<Self>, has: Has, answer: Response) -> Response {
        let size = answer.headers().get(header::CONTENT_LENGTH);
        let size = size.and_then(|v| v.to_str().ok()?.parse::<usize>().ok());
        if size.is_none_or(|size| size > 1 << 20) {
            return answer;
        }
        let message = tasks::blocking(move || {
            (self.message(&has, Some(WITH_ANSWER)).ok().flatten())
                .filter(|m| m.head.rows != Rows::Compare)
                .and_then(|m| m.bytes().ok())
                .filter(|bytes| bytes.len() <= BYTES_WITH_ANSWER)
        });
        // The reading that it waits for ends by itself.
        let Ok(Ok(Some(message))) = clock::timeout(WITH_ANSWER * 3, message).await else {
            return answer;
        };
        let (mut parts, body) = answer.into_parts();
        let Ok(body) = axum::body::to_bytes(body, 1 << 20).await else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        parts.headers.insert(wire::ANSWER, body.len().into());
        let all = [body.as_ref(), &message].concat();
        parts
            .headers
            .insert(header::CONTENT_LENGTH, all.len().into());
        Response::from_parts(parts, all.into())
    }

    /// Around the whole service, for the requests that a node passes on.
    pub(in crate::host) fn around(self: Arc<Self>, app: Router) -> Router {
        app.merge(self.clone().routes())
            .layer(axum::middleware::from_fn(
                move |mut request: Request, next: Next| {
                    let feed = self.clone();
                    async move {
                        let token = request.headers_mut().remove(wire::TOKEN);
                        let state = request.headers_mut().remove(wire::STATE);
                        let device = request.headers_mut().remove(wire::DEVICE);
                        let Some(token) = token else {
                            return next.run(request).await;
                        };
                        // Then it is as any other request. A page behind a node
                        // whose key was revoked is not signed out by that.
                        if !access::of_node(&feed.auth, &token) {
                            return next.run(request).await;
                        }
                        request.extensions_mut().insert(OfNode);
                        // The edge here only saw the line. All others could write
                        // any address, so this counts from a node alone.
                        if let Some(device) = device {
                            request.headers_mut().insert("x-forwarded-for", device);
                        }
                        let mut answer = next.run(request).await;
                        if !super::super::changes() {
                            answer
                                .headers_mut()
                                .insert(wire::READ, HeaderValue::from_static("1"));
                            return answer;
                        }
                        let has = state.and_then(|v| serde_json::from_slice(v.as_bytes()).ok());
                        match has {
                            Some(has) => feed.with_changes(has, answer).await,
                            None => answer,
                        }
                    }
                },
            ))
    }

    fn routes(self: Arc<Self>) -> Router {
        let (next, compare, parts) = (self.clone(), self.clone(), self.clone());
        let (check, read) = (self.clone(), self);
        Router::new()
            .route(
                super::NEXT,
                post(async move |Json(has): Json<Has>| next.next(has).await),
            )
            .route(
                super::COMPARE,
                post(async move |body: Bytes| {
                    blocking(move || {
                        let (groups, _) = body.as_chunks();
                        let groups: Vec<_> =
                            groups.iter().map(|one| u64::from_le_bytes(*one)).collect();
                        wire::pack(&compare.pages.compare(&groups)?)
                    })
                    .await
                }),
            )
            .route(
                super::PARTS,
                post(async move |Json(numbers): Json<Vec<u32>>| {
                    blocking(move || Ok(parts.pages.parts(&numbers)?.pages.bytes())).await
                }),
            )
            .route(
                super::CHECK,
                post(async move || {
                    blocking(move || Ok(serde_json::to_vec(&check.pages.check()?)?)).await
                }),
            )
            .route(
                super::READ_AT,
                post(async move |Json(asked): Json<Question>| read.told(&asked).await),
            )
            .layer(axum::middleware::from_fn(
                async |request: Request, next: Next| match request.extensions().get::<OfNode>() {
                    Some(_) => next.run(request).await,
                    None => StatusCode::NOT_FOUND.into_response(),
                },
            ))
    }

    async fn next(self: Arc<Self>, has: Has) -> Response {
        if has.ledger().is_none() {
            // The node says so, and goes on with what it has.
            return StatusCode::NOT_ACCEPTABLE.into_response();
        }
        if !has.left.is_empty() {
            let (auth, left) = (self.auth.clone(), has.left.clone());
            // The node says it again until the answer tells that they are gone.
            if !matches!(
                tasks::blocking(move || auth.end_left(&left)).await,
                Ok(Ok(()))
            ) {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
        }
        // A node that knows all so far waits for the next change.
        if has.order >= self.began && has.ledger().is_some_and(|one| !one.plain) {
            let since = Instant::now();
            loop {
                let second = Duration::from_secs(1);
                let mut stop = self.stop.clone();
                let stops = async move { drop(stop.wait_for(|stop| *stop).await) };
                tokio::select! {
                    () = self.service.notices.told_after(has.order) => {
                        clock::sleep(TOGETHER).await;
                        break;
                    }
                    () = stops => {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    () = clock::sleep(second) => {}
                }
                // Somebody signed in or out.
                let feed = self.clone();
                let moved = tasks::blocking(move || feed.persons_moved()).await;
                if since.elapsed() >= BEAT || !matches!(moved, Ok(Ok(false))) {
                    break;
                }
            }
        }
        blocking(move || self.message(&has, None)?.context("a message")?.bytes()).await
    }

    /// The digest of one read for the person of this service. A node has all that
    /// it is made of.
    async fn told(&self, asked: &Question) -> Response {
        if !super::serve::compared(asked) {
            return StatusCode::NOT_FOUND.into_response();
        }
        for _ in 0..5 {
            let at = self.pages.at();
            let Ok((status, digest)) = check::digest(&self.reads, &self.person, asked).await else {
                break;
            };
            let order = self.service.notices.told();
            if self.pages.at() == at {
                return Json(Told {
                    at,
                    order,
                    status,
                    digest,
                })
                .into_response();
            }
        }
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    }

    fn persons_moved(&self) -> Result<bool> {
        let here = self.auth.grants()?;
        let known = self.rows();
        let of = known.rows.iter();
        let count = of.filter(|(key, (value, _))| key.starts_with("p/") && value.is_some());
        Ok(count.count() != here.len()
            || here.iter().any(|(name, text)| {
                let row = known.rows.get(&format!("p/{name}"));
                row.and_then(|(value, _)| value.as_deref()) != Some(text)
            }))
    }
}

fn here(increment: &Increment) -> Result<(What, Vec<u8>)> {
    let bytes = increment.bytes();
    Ok((What::Here(bytes.len().try_into()?), bytes))
}

/// A node proved itself.
#[derive(Clone)]
struct OfNode;

async fn blocking(make: impl FnOnce() -> Result<Vec<u8>> + Send + 'static) -> Response {
    let since = now();
    match tasks::blocking(make).await {
        Ok(Ok(bytes)) => (
            [(header::CONTENT_TYPE, "application/octet-stream")],
            Body::from(bytes),
        )
            .into_response(),
        _ => {
            eprintln!("a copy got no changes after {} ms", now() - since);
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}
