//! The browser's side of a sign-in: started in one browser, finished once in
//! the same one, and turned into a session on this server.
use crate::{
    CALLBACK, Config, Credentials, Error, Refusal, SESSION_COOKIE, SIGN_IN, SIGN_OUT, SignIn,
    cookies,
    issuer::{Fetch, Issuer, Started},
    set_cookie,
    store::{Person, Persons, Secret, browser_key},
};
use aside::Mutex;
use axum::{
    Router,
    extract::{Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    io,
    sync::{Arc, PoisonError},
    time::UNIX_EPOCH,
};
use subtle::ConstantTimeEq;

const PENDING_COOKIE: &str = "__Host-sign-in";
/// Time to finish at the issuer, which keeps a started sign-in as long.
const PENDING_SECONDS: u64 = 300;
/// Anyone can start a sign-in, and each one takes a place at the issuer. It has
/// five for this service and locks the service out if we ask for more again and
/// again, so we stop before that.
const MAX_STARTS: usize = 4;
/// The last place is for a browser with a session. A new sign-in is its only
/// way to "sign out everywhere".
const SIGNED_IN_STARTS: usize = 1;
/// Of those for strangers one address never gets all, so that it cannot keep
/// everybody else out. A person who fails once can try again.
const ADDRESS_STARTS: usize = 2;
const TOO_MANY: &str = "too many started, wait five minutes";
/// A little longer than the issuer counts, because clocks differ.
const START_WINDOW: u64 = 320;
const MAX_LIFETIME: u64 = 30 * 24 * 3600;

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
pub fn unix_now() -> u64 {
    clock::wall()
        .duration_since(UNIX_EPOCH)
        .map_or(u64::MAX, |d| d.as_secs())
}

struct Pending {
    started: Started,
    expires: u64,
}

#[derive(Default)]
struct Starts {
    approvals: HashMap<String, u64>,
    /// By digest of the browser's cookie. Lost in a restart: start again.
    pending: HashMap<String, Pending>,
    /// When, and from which address.
    recent: Vec<(u64, String)>,
    push: std::collections::HashSet<String>,
}

pub struct Inner {
    pub config: Config,
    pub credentials: Credentials,
    pub(crate) persons: Persons,
    issuer: Issuer,
    clock: Clock,
    starts: Mutex<Starts>,
    sign_out: Arc<tokio::sync::Semaphore>,
}

impl Inner {
    pub fn new(config: Config, fetch: Fetch, clock: Clock) -> Result<Self, Error> {
        config.check_origins(&[])?;
        if config.owner.trim().is_empty() || config.owner.len() > 512 {
            return Err(Error::new("owner", "nonblank, at most 512 bytes"));
        }
        if !(60..=MAX_LIFETIME).contains(&config.session_seconds) {
            return Err(Error::new("session_seconds", "60 to 2592000"));
        }
        Ok(Self {
            credentials: Credentials::open(&config.state_dir)?,
            persons: Persons::open(&config.state_dir)?,
            issuer: Issuer::new(&config, fetch)?,
            config,
            clock,
            starts: Mutex::default(),
            sign_out: Arc::new(tokio::sync::Semaphore::new(1)),
        })
    }

    pub fn now(&self) -> u64 {
        (self.clock)()
    }

    fn scope<'a>(&self, origin: &'a str) -> &'a str {
        if origin == self.config.public_origin {
            ""
        } else {
            origin
        }
    }

    pub fn person(&self, origin: &str, token: &str) -> Result<Person, Refusal> {
        self.current_person(&browser_key(self.scope(origin), token))
    }

    fn current_person(&self, key: &str) -> Result<Person, Refusal> {
        let person = self.persons.read_person(key)?;
        let now = (self.clock)();
        // The upper end makes a shorter configured lifetime count at once.
        let current = person.expires > now
            && person.expires <= now.saturating_add(self.config.session_seconds);
        if current && person.issuer == self.config.issuer && person.subject == self.config.owner {
            Ok(person)
        } else {
            Err(Refusal::BadCredential)
        }
    }

    #[cfg(test)]
    pub(crate) fn record_test_approval(&self, token: &str) {
        self.starts()
            .approvals
            .insert(browser_key("", token), (self.clock)());
    }

    fn starts(&self) -> std::sync::MutexGuard<'_, Starts> {
        self.starts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn begin(&self, origin: &str, signed_in: bool, from: &str) -> Result<Response, Refusal> {
        let now = (self.clock)();
        {
            let mut starts = self.starts();
            starts.pending.retain(|_, p| p.expires > now);
            starts
                .recent
                .retain(|(at, _)| now.abs_diff(*at) < START_WINDOW);
            let kept = if signed_in { 0 } else { SIGNED_IN_STARTS };
            let of_address = starts.recent.iter().filter(|(_, by)| by == from).count();
            if starts.recent.len() >= MAX_STARTS - kept
                || !signed_in && of_address >= ADDRESS_STARTS
            {
                return Err(Refusal::Unavailable(TOO_MANY));
            }
            // Counted before the issuer is asked, and also if that fails.
            starts.recent.push((now, from.to_owned()));
        }
        let (address, started) = self.issuer.push(now, origin).await?;
        let secret = Secret::random().map_err(|_| Refusal::Unavailable("random numbers"))?;
        let cookie = set_cookie(PENDING_COOKIE, secret.expose(), PENDING_SECONDS)?;
        let expires = now.saturating_add(PENDING_SECONDS);
        self.starts().pending.insert(
            browser_key(self.scope(origin), secret.expose()),
            Pending { started, expires },
        );
        redirect(&address, [cookie])
    }

    async fn finish(
        self: &Arc<Self>,
        origin: &str,
        headers: &HeaderMap,
        answer: Answer,
    ) -> Result<Response, Refusal> {
        let sent = cookies(headers, PENDING_COOKIE)?;
        let [token] = sent.as_slice() else {
            return Err(Refusal::SignIn("start again in this browser"));
        };
        // Taken out before anything else is looked at: one try each.
        let scope = self.scope(origin).to_owned();
        let pending = self.starts().pending.remove(&browser_key(&scope, token));
        let started = pending
            .filter(|p| p.expires > (self.clock)())
            .map(|p| p.started)
            .ok_or(Refusal::SignIn("expired or already used"))?;
        let state = answer.state.unwrap_or_default();
        if !bool::from(state.as_bytes().ct_eq(started.state.as_bytes())) {
            return Err(Refusal::SignIn("state"));
        }
        if match answer.iss {
            Some(iss) => iss != self.config.issuer,
            None => matches!(self.config.registration, crate::Registration::V1 { .. }),
        } {
            return Err(Refusal::SignIn("issuer"));
        }
        let code = match (answer.code, answer.error) {
            (Some(code), None) if !code.is_empty() => code,
            _ => return Err(Refusal::SignIn("not approved")),
        };

        let clock = &self.clock;
        let (subject, approved) = self.issuer.exchange(code, started, || clock()).await?;
        let namespace = scope.clone();
        let earlier = cookies(headers, SESSION_COOKIE)?;
        let this = Arc::clone(self);
        let secret =
            tasks::blocking(move || this.open_session(&scope, subject, approved, &earlier))
                .await
                .map_err(io::Error::other)
                .flatten()
                .map_err(|_| Refusal::Unavailable("session store"))?
                .ok_or(Refusal::SignIn("approval ended, sign in again"))?;
        {
            let mut starts = self.starts();
            let now = (self.clock)();
            starts
                .approvals
                .retain(|_, at| at.saturating_add(300) > now);
            starts
                .approvals
                .insert(browser_key(&namespace, secret.expose()), approved);
        }
        redirect(
            "/",
            [
                set_cookie(SESSION_COOKIE, secret.expose(), self.config.session_seconds)?,
                set_cookie(PENDING_COOKIE, "", 0)?,
            ],
        )
    }

    fn open_session(
        &self,
        scope: &str,
        subject: String,
        approved: u64,
        earlier: &[String],
    ) -> io::Result<Option<Secret>> {
        let _lock = self.persons.exclusive()?;
        // The exchange may have left the pending list before sign-out,
        // or have been handled by a different process sharing this store.
        if self
            .persons
            .cutoff(&self.config.issuer, &subject)?
            .is_some_and(|end| approved <= end)
        {
            return Ok(None);
        }
        let now = (self.clock)();
        self.persons.sweep(now)?;
        for token in earlier {
            self.persons.remove(scope, token)?;
        }
        self.persons
            .create(
                scope,
                &Person {
                    issuer: self.config.issuer.clone(),
                    subject,
                    expires: now.saturating_add(self.config.session_seconds),
                },
            )
            .map(Some)
    }
}

/// What the issuer sends back. A repeated field is refused. `iss` is optional only on v4.
#[derive(Deserialize)]
struct Answer {
    code: Option<String>,
    state: Option<String>,
    iss: Option<String>,
    error: Option<String>,
}

pub fn routes(signin: SignIn) -> Router {
    Router::new()
        .route("/v1/me", get(me))
        .route(SIGN_IN, get(begin))
        .route(CALLBACK, get(finish))
        .route(SIGN_OUT, post(end))
        .with_state(signin)
}

async fn me(State(signin): State<SignIn>, headers: HeaderMap) -> Result<Response, Refusal> {
    signin.origin(&headers)?;
    let sessions = cookies(&headers, SESSION_COOKIE)?;
    let [token] = sessions.as_slice() else {
        return Err(Refusal::BadCredential);
    };
    if headers.contains_key(header::AUTHORIZATION) {
        return Err(Refusal::BadCredential);
    }
    let person = signin.0.person(signin.address(&headers)?, token)?;
    let view = crate::generated::BrowserSession {
        person: person.subject,
        expires_ms: person
            .expires
            .checked_mul(1000)
            .ok_or(Refusal::Unavailable("session expiry"))?,
    };
    Ok(private(axum::Json(view).into_response()))
}

/// Only a person who opens the address starts a sign-in: no picture, script or
/// frame of any page, and no page of another site. The issuer is of our site
/// and links here. A browser without these headers (Safari before 16.4) passes.
fn opened(headers: &HeaderMap) -> bool {
    let all = |name: &str, good: fn(&[u8]) -> bool| {
        headers.get_all(name).iter().all(|v| good(v.as_bytes()))
    };
    all("sec-fetch-site", |v| v != b"cross-site")
        && all("sec-fetch-mode", |v| v == b"navigate")
        && all("sec-fetch-dest", |v| v == b"document")
}

/// The device that asks. The edge writes this header itself and drops what a
/// client sent, so the last entry is the address that it saw. A program of this
/// host that asks without the edge has none, and they all count as one.
fn from(headers: &HeaderMap) -> &str {
    let all = headers.get_all("x-forwarded-for").iter().next_back();
    let all = all.and_then(|v| v.to_str().ok()).unwrap_or("");
    all.rsplit(',').next().unwrap_or("").trim()
}

async fn begin(State(signin): State<SignIn>, headers: HeaderMap) -> Result<Response, Refusal> {
    signin.origin(&headers)?;
    if !opened(&headers) {
        return Ok(page(Refusal::WrongOrigin));
    }
    let person = signin.identify(&axum::http::Method::GET, &headers);
    let signed_in = matches!(person, Ok(crate::Who::Person { .. }));
    Ok(signin
        .0
        .begin(signin.address(&headers)?, signed_in, from(&headers))
        .await
        .unwrap_or_else(page))
}

async fn finish(
    State(signin): State<SignIn>,
    headers: HeaderMap,
    answer: Result<Query<Answer>, QueryRejection>,
) -> Response {
    let origin = match signin.address(&headers) {
        Ok(origin) => origin,
        Err(e) => return page(e),
    };
    match answer {
        Ok(Query(answer)) => signin
            .0
            .finish(origin, &headers, answer)
            .await
            .unwrap_or_else(page),
        Err(_) => page(Refusal::SignIn("answer of the issuer")),
    }
}

/// Works without a live session too, so the browser always gets rid of it.
async fn end(State(signin): State<SignIn>, headers: HeaderMap) -> Result<Response, Refusal> {
    if !signin.origin(&headers)? {
        return Err(Refusal::WrongOrigin);
    }
    let tokens = cookies(&headers, SESSION_COOKIE)?;
    let scope = signin.0.scope(signin.address(&headers)?).to_owned();
    let inner = Arc::clone(&signin.0);
    tasks::blocking(move || {
        tokens
            .iter()
            .try_for_each(|token| inner.persons.remove(&scope, token).map(drop))
    })
    .await
    .map_err(io::Error::other)
    .flatten()
    .map_err(|_| Refusal::Unavailable("session store"))?;
    signed_out()
}

/// The browser forgets its cookie.
fn signed_out() -> Result<Response, Refusal> {
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, set_cookie(SESSION_COOKIE, "", 0)?);
    Ok(response)
}

/// A sign-out on a host that answers from a copy. It holds there at once and
/// over a restart, whether the service that decides can be reached or not.
impl SignIn {
    /// Ends the session of this browser here. None if there is none here, so
    /// that only the other service knows. Blocks until it is on disk.
    pub fn leave(&self, headers: &HeaderMap) -> Result<Option<Response>, Refusal> {
        if !self.origin(headers)? {
            return Err(Refusal::WrongOrigin);
        }
        let mut here = false;
        for name in self.names(headers)? {
            here |=
                (self.0.persons.leave(&name)).map_err(|_| Refusal::Unavailable("session store"))?;
        }
        here.then(signed_out).transpose()
    }

    /// Whether the session of this request ended here.
    pub fn has_left(&self, headers: &HeaderMap) -> bool {
        let names = self.names(headers).unwrap_or_default();
        names.iter().any(|name| self.0.persons.has_left(name))
    }

    fn names(&self, headers: &HeaderMap) -> Result<Vec<String>, Refusal> {
        let scope = self.0.scope(self.address(headers)?);
        let tokens = cookies(headers, SESSION_COOKIE)?;
        Ok(tokens.iter().map(|t| browser_key(scope, t)).collect())
    }
}

fn redirect<const N: usize>(to: &str, cookies: [HeaderValue; N]) -> Result<Response, Refusal> {
    let to = HeaderValue::from_str(to).map_err(|_| Refusal::Unavailable("issuer address"))?;
    let mut response = StatusCode::SEE_OTHER.into_response();
    let headers = response.headers_mut();
    headers.insert(header::LOCATION, to);
    for cookie in cookies {
        headers.append(header::SET_COOKIE, cookie);
    }
    Ok(private(response))
}

/// The words the page has a message for (`web/src/service/signInAnswer.ts`).
fn word(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::SignIn("not approved") => "cancelled",
        Refusal::SignIn("expired or already used" | "start again in this browser") => "expired",
        Refusal::Unavailable(TOO_MANY) => "busy",
        Refusal::Unavailable(_) => "unavailable",
        _ => "failed",
    }
}

/// Goes back into the app, which says it in its own words. An installed app has
/// no address bar and no way back from here. The text stays for the case that
/// the app does not open. It never starts a sign-in by itself.
fn page(refusal: Refusal) -> Response {
    let (status, _, rule) = refusal.parts();
    let word = word(refusal);
    let body = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
         <meta http-equiv=refresh content=\"0;url=/?sign-in={word}\">\
         <title>Sign-in</title><p>Sign-in did not work ({rule}).</p>\
         <p><a href=\"{SIGN_IN}\">Try again</a></p><p><a href=\"/\">Back to Matrix</a></p>"
    );
    private((status, axum::response::Html(body)).into_response())
}

/// The address of a callback holds a code: keep it out of caches and referrers.
fn private(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'",
        ),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

impl SignIn {
    /// An issuer redirect still needs this process's in-memory challenge.
    pub fn pending_signin(&self) -> bool {
        let now = (self.0.clock)();
        self.0.starts().pending.values().any(|p| p.expires > now)
    }

    /// Recheck an already identified browser after the HTTP response ends.
    /// Keep only the scoped store key, never the cookie or the request.
    pub fn browser_check(
        &self,
        headers: &HeaderMap,
    ) -> Result<Arc<dyn Fn() -> bool + Send + Sync>, Refusal> {
        let tokens = cookies(headers, SESSION_COOKIE)?;
        let [token] = tokens.as_slice() else {
            return Err(Refusal::BadCredential);
        };
        let key = browser_key(self.0.scope(self.address(headers)?), token);
        let inner = self.0.clone();
        // An all-browser sign-out removes the current grant last. A
        // pending send must not slip through during push cleanup.
        Ok(Arc::new(move || {
            inner.sign_out.available_permits() != 0 && inner.current_person(&key).is_ok()
        }))
    }

    /// Optional, owner-only. A restart requires fresh issuer approval.
    pub fn all_browsers(&self, clear: impl Fn() -> bool + Clone + Send + Sync + 'static) -> Router {
        let auth = self.clone();
        Router::new().route(
            "/auth/sign-out-all",
            post(move |headers: HeaderMap| async move {
                // Only a verified request can close admission. Give it priority
                // before queueing, then recheck under the exclusive file lock.
                auth.recent_browser(&headers)?;
                let priority = auth
                    .0
                    .sign_out
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| StatusCode::CONFLICT)?;
                tasks::blocking(move || {
                    let _priority = priority;
                    auth.end_all(headers, clear)
                })
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            }),
        )
    }

    /// Same proof as all-browser sign-out. Returns its exclusive Unix deadline.
    /// Hold browser_registration through dispatch to serialize with revocation.
    pub fn recent_browser(&self, headers: &HeaderMap) -> Result<u64, StatusCode> {
        let denied = StatusCode::FORBIDDEN;
        if !matches!(
            self.identify(&axum::http::Method::POST, headers),
            Ok(crate::Who::Person { .. })
        ) {
            return Err(denied);
        }
        let tokens = cookies(headers, SESSION_COOKIE).map_err(|_| denied)?;
        let [token] = tokens.as_slice() else {
            return Err(denied);
        };
        let scope = self.0.scope(self.address(headers).map_err(|_| denied)?);
        self.approval_deadline(&browser_key(scope, token))
    }

    fn approval_deadline(&self, key: &str) -> Result<u64, StatusCode> {
        let now = (self.0.clock)();
        self.0
            .starts()
            .approvals
            .get(key)
            .copied()
            .filter(|at| *at <= now.saturating_add(60) && at.saturating_add(300) > now)
            .map(|at| at.saturating_add(300))
            .ok_or(StatusCode::PRECONDITION_REQUIRED)
    }

    fn end_all(
        &self,
        headers: HeaderMap,
        clear: impl Fn() -> bool,
    ) -> Result<Response, StatusCode> {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let denied = StatusCode::FORBIDDEN;
        let inner = &self.0;
        let _lock = inner.persons.exclusive().map_err(|_| unavailable)?;
        let Ok(crate::Who::Person { subject }) = self.identify(&axum::http::Method::POST, &headers)
        else {
            return Err(denied);
        };
        let tokens = cookies(&headers, SESSION_COOKIE).map_err(|_| denied)?;
        let [token] = tokens.as_slice() else {
            return Err(denied);
        };
        let scope = inner.scope(self.address(&headers).map_err(|_| denied)?);
        let key = browser_key(scope, token);
        self.approval_deadline(&key)?;
        let others = inner
            .persons
            .remove_others(&key, &inner.config.issuer, &subject, (inner.clock)())
            .map_err(|_| unavailable)?;
        inner.starts().pending.clear();
        if !clear() {
            return Err(unavailable);
        }
        let current = inner
            .persons
            .remove(scope, token)
            .map_err(|_| unavailable)?;
        let unresolved = others.unresolved;
        let mut response = if unresolved == 0 {
            StatusCode::NO_CONTENT.into_response()
        } else {
            let mut partial = (
                unavailable,
                format!("Session records that could not be checked or removed: {unresolved}."),
            )
                .into_response();
            partial
                .headers_mut()
                .insert("x-matrix-unresolved", HeaderValue::from(unresolved));
            partial
        };
        response.headers_mut().insert(
            "x-matrix-revoked",
            HeaderValue::from(others.removed + u64::from(current)),
        );
        response.headers_mut().append(
            header::SET_COOKIE,
            set_cookie(SESSION_COOKIE, "", 0).map_err(|_| unavailable)?,
        );
        Ok(response)
    }
}

impl SignIn {
    /// Hold across a browser registration, including a fresh identity check.
    /// A concurrent revocation means the caller cannot register.
    pub fn browser_registration(&self) -> io::Result<std::fs::File> {
        let guard = self.0.persons.shared()?;
        if self.0.sign_out.available_permits() == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(guard)
    }
}

impl SignIn {
    /// Optional read for the browser that owns the grants.
    pub fn browser_inventory(&self) -> Router {
        let auth = self.clone();
        Router::new().route(
            "/v1/settings/security",
            get(move |headers: HeaderMap| async move {
                tasks::blocking(move || auth.inventory(&headers))
                    .await
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            }),
        )
    }

    fn inventory(&self, headers: &HeaderMap) -> Result<Response, StatusCode> {
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        let denied = StatusCode::FORBIDDEN;
        let _guard = self.0.persons.shared().map_err(|_| unavailable)?;
        if !matches!(
            self.identify(&axum::http::Method::GET, headers),
            Ok(crate::Who::Person { .. })
        ) {
            return Err(denied);
        }
        let tokens = cookies(headers, SESSION_COOKIE).map_err(|_| denied)?;
        let [token] = tokens.as_slice() else {
            return Err(denied);
        };
        let scope = self.0.scope(self.address(headers).map_err(|_| denied)?);
        let current = browser_key(scope, token);
        let data = self
            .0
            .persons
            .inventory(&current, &self.1, &self.0.config, (self.0.clock)())
            .map_err(|_| unavailable)?;
        Ok(private(axum::Json(data).into_response()))
    }

    /// Check the same browser as all-browser sign-out. Keep revocation
    /// serialized through the write and check the clock inside its transaction.
    pub fn browser_edit<T>(
        &self,
        headers: &HeaderMap,
        owner: &str,
        write: impl FnOnce(&dyn Fn() -> bool) -> T,
    ) -> Result<T, StatusCode> {
        let _lock = self
            .0
            .persons
            .exclusive()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let denied = StatusCode::FORBIDDEN;
        let valid = || {
            self.identify(&axum::http::Method::POST, headers)
                .is_ok_and(|w| matches!(w, crate::Who::Person {subject} if subject == owner))
        };
        if !valid() {
            return Err(denied);
        }
        Ok(write(&|| self.recent_browser(headers).is_ok()))
    }
}

struct PushSlot(Arc<Inner>, String);

impl Drop for PushSlot {
    fn drop(&mut self) {
        self.0.starts().push.remove(&self.1);
    }
}

impl SignIn {
    /// Limit admitted push work before spawning. The caller already identified
    /// the person and must still recheck under browser_registration at write time.
    pub fn reserve_push(
        &self,
        headers: &HeaderMap,
    ) -> Result<impl Drop + Send + use<>, StatusCode> {
        let denied = StatusCode::FORBIDDEN;
        let cookies = cookies(headers, SESSION_COOKIE).map_err(|_| denied)?;
        let [token] = cookies.as_slice() else {
            return Err(denied);
        };
        let scope = self.0.scope(self.address(headers).map_err(|_| denied)?);
        let key = browser_key(scope, token);
        let mut starts = self.0.starts();
        if self.0.sign_out.available_permits() == 0 {
            return Err(StatusCode::CONFLICT);
        }
        // At most one outstanding operation per browser and eight overall.
        if starts.push.len() >= 8 || !starts.push.insert(key.clone()) {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        Ok(PushSlot(self.0.clone(), key))
    }
}
