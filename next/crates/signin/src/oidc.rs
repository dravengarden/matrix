//! The browser's side of a sign-in: started in one browser, finished once in
//! the same one, and turned into a session on this server.
use crate::{
    CALLBACK, Config, Credentials, Error, Refusal, SESSION_COOKIE, SIGN_IN, SIGN_OUT, SignIn,
    cookies,
    issuer::{Fetch, Issuer, Started},
    set_cookie,
    store::{Person, Persons, Secret, browser_key},
};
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
    sync::{Arc, Mutex, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;

#[path = "app.rs"]
mod app;

const PENDING_COOKIE: &str = "__Host-sign-in";
/// Time to finish at the issuer, which keeps a started sign-in as long.
const PENDING_SECONDS: u64 = 300;
/// Anyone can start a sign-in, and each one takes a place at the issuer. It has
/// five for this service and locks the service out if we ask for more again and
/// again, so we stop before that.
const MAX_STARTS: usize = 4;
/// A little longer than the issuer counts, because clocks differ.
const START_WINDOW: u64 = 320;
const MAX_LIFETIME: u64 = 30 * 24 * 3600;

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(u64::MAX, |d| d.as_secs())
}

struct Pending {
    started: Started,
    challenge: Option<[u8; 32]>,
    expires: u64,
}

#[derive(Default)]
struct Starts {
    /// By digest of the browser's cookie. Lost in a restart: start again.
    pending: HashMap<String, Pending>,
    recent: Vec<u64>,
    apps: HashMap<String, app::Grant>,
}

pub struct Inner {
    pub config: Config,
    pub credentials: Credentials,
    persons: Persons,
    issuer: Issuer,
    clock: Clock,
    starts: Mutex<Starts>,
}

impl Inner {
    pub fn new(config: Config, fetch: Fetch, clock: Clock) -> Result<Self, Error> {
        config.check_origins(&[])?;
        if let Some(link) = &config.app_return {
            app::check_link(link)?;
        }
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
        })
    }

    fn scope<'a>(&self, origin: &'a str) -> &'a str {
        if origin == self.config.public_origin {
            ""
        } else {
            origin
        }
    }

    pub fn person(&self, origin: &str, token: &str) -> Result<Person, Refusal> {
        let person = self.persons.read(self.scope(origin), token)?;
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

    fn starts(&self) -> std::sync::MutexGuard<'_, Starts> {
        self.starts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn begin(&self, origin: &str, challenge: Option<[u8; 32]>) -> Result<Response, Refusal> {
        let now = (self.clock)();
        {
            let mut starts = self.starts();
            starts.pending.retain(|_, p| p.expires > now);
            starts.recent.retain(|at| now.abs_diff(*at) < START_WINDOW);
            if starts.recent.len() >= MAX_STARTS {
                return Err(Refusal::Unavailable("too many started, wait five minutes"));
            }
            // Counted before the issuer is asked, and also if that fails.
            starts.recent.push(now);
        }
        let (address, started) = self.issuer.push(now, origin).await?;
        let secret = Secret::random().map_err(|_| Refusal::Unavailable("random numbers"))?;
        let cookie = set_cookie(PENDING_COOKIE, secret.expose(), PENDING_SECONDS)?;
        let expires = now.saturating_add(PENDING_SECONDS);
        self.starts().pending.insert(
            browser_key(self.scope(origin), secret.expose()),
            Pending {
                started,
                expires,
                challenge,
            },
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
        let Pending {
            started, challenge, ..
        } = pending
            .filter(|p| p.expires > (self.clock)())
            .ok_or(Refusal::SignIn("expired or already used"))?;
        let state = answer.state.unwrap_or_default();
        if !bool::from(state.as_bytes().ct_eq(started.state.as_bytes())) {
            return Err(Refusal::SignIn("state"));
        }
        if answer.iss.is_some_and(|iss| iss != self.config.issuer) {
            return Err(Refusal::SignIn("issuer"));
        }
        let code = match (answer.code, answer.error) {
            (Some(code), None) if !code.is_empty() => code,
            _ => return Err(Refusal::SignIn("not approved")),
        };

        let clock = &self.clock;
        let subject = self.issuer.exchange(code, started, || clock()).await?;
        if let Some(challenge) = challenge {
            return self.return_to_app(origin, challenge, subject);
        }
        let cookie = self.session_cookie(scope, subject, headers).await?;
        redirect("/", [cookie, set_cookie(PENDING_COOKIE, "", 0)?])
    }

    async fn session_cookie(
        self: &Arc<Self>,
        scope: String,
        subject: String,
        headers: &HeaderMap,
    ) -> Result<HeaderValue, Refusal> {
        let earlier = cookies(headers, SESSION_COOKIE)?;
        let this = Arc::clone(self);
        let secret =
            tokio::task::spawn_blocking(move || this.open_session(&scope, subject, &earlier))
                .await
                .map_err(io::Error::other)
                .flatten()
                .map_err(|_| Refusal::Unavailable("session store"))?;
        set_cookie(SESSION_COOKIE, secret.expose(), self.config.session_seconds)
    }

    fn open_session(&self, scope: &str, subject: String, earlier: &[String]) -> io::Result<Secret> {
        let now = (self.clock)();
        self.persons.sweep(now)?;
        for token in earlier {
            self.persons.remove(scope, token)?;
        }
        self.persons.create(
            scope,
            &Person {
                issuer: self.config.issuer.clone(),
                subject,
                expires: now.saturating_add(self.config.session_seconds),
            },
        )
    }
}

/// What the issuer sends back. A repeated field is refused. `iss` is optional
/// because there is one issuer only; the ID token always names it.
#[derive(Deserialize)]
struct Answer {
    code: Option<String>,
    state: Option<String>,
    iss: Option<String>,
    error: Option<String>,
}

pub fn routes(signin: SignIn) -> Router {
    let mut routes = Router::new();
    if signin.0.config.app_return.is_some() {
        routes = routes.route(
            crate::APP,
            post(app::exchange).layer(axum::extract::DefaultBodyLimit::max(2048)),
        );
    }
    routes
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

async fn begin(
    State(signin): State<SignIn>,
    headers: HeaderMap,
    query: Result<Query<crate::generated::SignInQuery>, QueryRejection>,
) -> Result<Response, Refusal> {
    signin.origin(&headers)?;
    let Ok(challenge) = query
        .map_err(|_| ())
        .and_then(|Query(q)| app::challenge(&signin.0.config, q).map_err(|_| ()))
    else {
        return Ok(app::problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid sign-in request",
        ));
    };
    Ok(signin
        .0
        .begin(signin.address(&headers)?, challenge)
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
    tokio::task::spawn_blocking(move || {
        tokens
            .iter()
            .try_for_each(|token| inner.persons.remove(&scope, token).map(drop))
    })
    .await
    .map_err(io::Error::other)
    .flatten()
    .map_err(|_| Refusal::Unavailable("session store"))?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .append(header::SET_COOKIE, set_cookie(SESSION_COOKIE, "", 0)?);
    Ok(response)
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

/// A person sees this, so it offers the way on. Only fixed text goes in.
fn page(refusal: Refusal) -> Response {
    let (status, _, rule) = refusal.parts();
    let body = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
         <title>Sign-in</title><p>Sign-in did not work ({rule}).</p>\
         <p><a href=\"{SIGN_IN}\">Try again</a></p>"
    );
    private((status, axum::response::Html(body)).into_response())
}

/// The address of a callback holds a code: keep it out of caches and referrers.
fn private(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}
