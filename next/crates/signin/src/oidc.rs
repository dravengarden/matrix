//! OpenID Connect code flow with PKCE, state and nonce, for one issuer and one
//! owner. Protocol and signatures are the work of `openidconnect`.
use crate::{
    CALLBACK, Config, Credentials, Error, Refusal, SESSION_COOKIE, SIGN_IN, SIGN_OUT, SignIn,
    cookies, set_cookie,
    store::{Person, Persons, Secret, digest},
};
use axum::{
    Router,
    extract::{Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use openidconnect::{
    AsyncHttpClient, AuthorizationCode, ClientId, ClientSecret, CsrfToken, HttpRequest,
    HttpResponse, IssuerUrl, Nonce, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl,
    TokenResponse,
    core::{
        CoreAuthenticationFlow, CoreClient, CoreIdTokenVerifier, CoreJwsSigningAlgorithm,
        CoreProviderMetadata,
    },
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::sync::Semaphore;

const PENDING_COOKIE: &str = "__Host-sign-in";
/// Time to finish at the issuer.
const PENDING_SECONDS: u64 = 300;
/// Anyone can start a sign-in. The oldest gives way, so nobody can lock the
/// owner out by leaving many open.
const MAX_PENDING: usize = 10_000;
const MAX_BODY: usize = 64 * 1024;
const MAX_LIFETIME: u64 = 30 * 24 * 3600;
/// How long the start of a sign-in may use an earlier discovery, and how long
/// it waits after a failed one.
const DISCOVERY_SECONDS: u64 = 600;
const RETRY_SECONDS: u64 = 5;

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
pub type Fetched = Pin<Box<dyn Future<Output = io::Result<HttpResponse>> + Send>>;
/// The only way out to the issuer.
pub struct Fetch(pub Box<dyn Fn(HttpRequest) -> Fetched + Send + Sync>);

impl<'c> AsyncHttpClient<'c> for Fetch {
    type Error = io::Error;
    type Future = Fetched;
    fn call(&'c self, request: HttpRequest) -> Fetched {
        (self.0)(request)
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(u64::MAX, |d| d.as_secs())
}

/// No redirects, a time limit and a size limit. `only` is off in a test that
/// has no certificate.
pub fn https(only: bool) -> Result<Fetch, Error> {
    let client = reqwest::Client::builder()
        .https_only(only)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| Error::new("https", e))?;
    Ok(Fetch(Box::new(move |request| {
        let client = client.clone();
        Box::pin(async move {
            let request = reqwest::Request::try_from(request).map_err(io::Error::other)?;
            let mut answer = client.execute(request).await.map_err(io::Error::other)?;
            let mut body = Vec::new();
            while let Some(chunk) = answer.chunk().await.map_err(io::Error::other)? {
                if body.len() + chunk.len() > MAX_BODY {
                    return Err(io::Error::other("answer too large"));
                }
                body.extend_from_slice(&chunk);
            }
            let mut response = HttpResponse::new(body);
            *response.status_mut() = answer.status();
            *response.headers_mut() = answer.headers().clone();
            Ok(response)
        })
    })))
}

struct Pending {
    state: CsrfToken,
    nonce: Nonce,
    verifier: PkceCodeVerifier,
    expires: u64,
}

struct Discovery {
    at: u64,
    found: Option<CoreProviderMetadata>,
}

pub struct Inner {
    pub config: Config,
    pub credentials: Credentials,
    persons: Persons,
    issuer: IssuerUrl,
    callback: RedirectUrl,
    fetch: Fetch,
    clock: Clock,
    /// By digest of the browser's cookie. Lost in a restart: start again.
    pending: Mutex<HashMap<String, Pending>>,
    discovery: tokio::sync::Mutex<Option<Discovery>>,
    /// Bounds the exchanges that callbacks cause at the issuer.
    exchanges: Semaphore,
}

impl Inner {
    pub fn new(config: Config, fetch: Fetch, clock: Clock) -> Result<Self, Error> {
        let issuer = url::Url::parse(&config.issuer).map_err(|e| Error::new("issuer", e))?;
        if issuer.scheme() != "https" || issuer.query().is_some() || issuer.fragment().is_some() {
            return Err(Error::new("issuer", "https without query or fragment"));
        }
        let origin =
            url::Url::parse(&config.public_origin).map_err(|e| Error::new("public_origin", e))?;
        if origin.scheme() != "https"
            || origin.origin().ascii_serialization() != config.public_origin
        {
            return Err(Error::new(
                "public_origin",
                "https://name, nothing after the name",
            ));
        }
        if config.client_id.trim().is_empty() {
            return Err(Error::new("client_id", "nonblank"));
        }
        if config.owner.trim().is_empty() || config.owner.len() > 512 {
            return Err(Error::new("owner", "nonblank, at most 512 bytes"));
        }
        if !(60..=MAX_LIFETIME).contains(&config.session_seconds) {
            return Err(Error::new("session_seconds", "60 to 2592000"));
        }
        client_secret(&config.client_secret_file)
            .map_err(|e| Error::new("client_secret_file", e))?;
        Ok(Self {
            credentials: Credentials::open(&config.state_dir)?,
            persons: Persons::open(&config.state_dir)?,
            issuer: IssuerUrl::new(config.issuer.clone()).map_err(|e| Error::new("issuer", e))?,
            callback: RedirectUrl::new(format!("{}{CALLBACK}", config.public_origin))
                .map_err(|e| Error::new("public_origin", e))?,
            config,
            fetch,
            clock,
            pending: Mutex::default(),
            discovery: tokio::sync::Mutex::default(),
            exchanges: Semaphore::new(4),
        })
    }

    pub fn person(&self, token: &str) -> Result<String, Refusal> {
        let person = self.persons.read(token)?;
        let now = (self.clock)();
        // The upper end makes a shorter configured lifetime count at once.
        let current = person.expires > now
            && person.expires <= now.saturating_add(self.config.session_seconds);
        if current && person.issuer == self.config.issuer && person.subject == self.config.owner {
            Ok(person.subject)
        } else {
            Err(Refusal::BadCredential)
        }
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, HashMap<String, Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remember(&self, pending: Pending) -> Secret {
        let secret = Secret::random();
        let now = (self.clock)();
        let mut all = self.pending();
        if all.len() >= MAX_PENDING {
            all.retain(|_, p| p.expires > now);
        }
        if all.len() >= MAX_PENDING {
            let oldest = all.iter().min_by_key(|(_, p)| p.expires);
            if let Some(key) = oldest.map(|(key, _)| key.clone()) {
                all.remove(&key);
            }
        }
        all.insert(digest(secret.expose()), pending);
        secret
    }

    async fn discover(&self) -> Result<CoreProviderMetadata, Refusal> {
        // The library compares the issuer in the answer with ours.
        let found = CoreProviderMetadata::discover_async(self.issuer.clone(), &self.fetch)
            .await
            .map_err(|_| Refusal::Unavailable("issuer discovery"))?;
        if found.authorization_endpoint().url().scheme() != "https" {
            return Err(Refusal::Unavailable("issuer without https"));
        }
        Ok(found)
    }

    /// For the start of a sign-in, which strangers can ask for at will.
    async fn discovered(&self) -> Result<CoreProviderMetadata, Refusal> {
        let mut kept = self.discovery.lock().await;
        let now = (self.clock)();
        if let Some(last) = &*kept {
            let age = now.abs_diff(last.at);
            match &last.found {
                Some(found) if age < DISCOVERY_SECONDS => return Ok(found.clone()),
                None if age < RETRY_SECONDS => {
                    return Err(Refusal::Unavailable("issuer discovery"));
                }
                _ => {}
            }
        }
        let found = self.discover().await;
        *kept = Some(Discovery {
            at: now,
            found: found.as_ref().ok().cloned(),
        });
        found
    }

    async fn begin(&self) -> Result<Response, Refusal> {
        let provider = self.discovered().await?;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let client = CoreClient::from_provider_metadata(
            provider,
            ClientId::new(self.config.client_id.clone()),
            None,
        )
        .set_redirect_uri(self.callback.clone());
        // The library adds the scope `openid`; nothing else is needed.
        let (address, state, nonce) = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .set_pkce_challenge(challenge)
            .url();
        let secret = self.remember(Pending {
            state,
            nonce,
            verifier,
            expires: (self.clock)().saturating_add(PENDING_SECONDS),
        });
        let cookie = set_cookie(PENDING_COOKIE, secret.expose(), PENDING_SECONDS)?;
        redirect(address.as_str(), [cookie])
    }

    async fn finish(
        self: &Arc<Self>,
        headers: &HeaderMap,
        answer: Answer,
    ) -> Result<Response, Refusal> {
        let started = cookies(headers, PENDING_COOKIE)?;
        let [token] = started.as_slice() else {
            return Err(Refusal::SignIn("start again in this browser"));
        };
        // Taken out before anything else is looked at: one try each.
        let pending = self.pending().remove(&digest(token));
        let pending = pending
            .filter(|p| p.expires > (self.clock)())
            .ok_or(Refusal::SignIn("expired or already used"))?;
        let state = answer.state.unwrap_or_default();
        if !bool::from(state.as_bytes().ct_eq(pending.state.secret().as_bytes())) {
            return Err(Refusal::SignIn("state"));
        }
        if answer.iss.as_deref() != Some(self.config.issuer.as_str()) {
            return Err(Refusal::SignIn("issuer"));
        }
        let code = match (answer.code, answer.error) {
            (Some(code), None) if !code.is_empty() => code,
            _ => return Err(Refusal::SignIn("not approved")),
        };

        let subject = self
            .exchange(code, pending.verifier, &pending.nonce)
            .await?;
        let earlier = cookies(headers, SESSION_COOKIE)?;
        let this = Arc::clone(self);
        let secret = tokio::task::spawn_blocking(move || this.open_session(subject, &earlier))
            .await
            .map_err(io::Error::other)
            .flatten()
            .map_err(|_| Refusal::Unavailable("session store"))?;
        redirect(
            "/",
            [
                set_cookie(SESSION_COOKIE, secret.expose(), self.config.session_seconds)?,
                set_cookie(PENDING_COOKIE, "", 0)?,
            ],
        )
    }

    /// The verified subject, which is always the owner.
    async fn exchange(
        &self,
        code: String,
        verifier: PkceCodeVerifier,
        nonce: &Nonce,
    ) -> Result<String, Refusal> {
        let _slot = self
            .exchanges
            .acquire()
            .await
            .map_err(|_| Refusal::Unavailable("stopping"))?;
        let secret = client_secret(&self.config.client_secret_file)
            .map_err(|_| Refusal::Unavailable("client secret"))?;
        // Always the issuer's present keys.
        let provider = self.discover().await?;
        let client_id = ClientId::new(self.config.client_id.clone());
        let keys = provider.jwks().clone();
        let client =
            CoreClient::from_provider_metadata(provider, client_id.clone(), Some(secret.clone()))
                .set_redirect_uri(self.callback.clone());
        let tokens = client
            .exchange_code(AuthorizationCode::new(code))
            .map_err(|_| Refusal::Unavailable("issuer without token endpoint"))?
            .set_pkce_verifier(verifier)
            .request_async(&self.fetch)
            .await
            .map_err(|_| Refusal::SignIn("code"))?;

        let now = (self.clock)();
        let clock = self.clock.clone();
        // Issuer, audience, signature, expiry and nonce are its default checks.
        let check = CoreIdTokenVerifier::new_confidential_client(
            client_id.clone(),
            secret,
            self.issuer.clone(),
            keys,
        )
        .set_allowed_algs([CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256])
        .set_time_fn(move || time(clock()))
        .set_issue_time_verifier_fn(move |issued| {
            let fresh = time(now.saturating_sub(PENDING_SECONDS))..=time(now.saturating_add(60));
            if fresh.contains(&issued) {
                Ok(())
            } else {
                Err("issue time".into())
            }
        });
        let claims = tokens
            .id_token()
            .ok_or(Refusal::SignIn("no ID token"))?
            .claims(&check, nonce)
            .map_err(|_| Refusal::SignIn("ID token"))?;
        if claims.authorized_party().is_some_and(|p| *p != client_id) {
            return Err(Refusal::SignIn("ID token"));
        }
        let subject = claims.subject().as_str();
        if subject != self.config.owner {
            return Err(Refusal::SignIn("not the owner"));
        }
        Ok(subject.to_owned())
    }

    fn open_session(&self, subject: String, earlier: &[String]) -> io::Result<Secret> {
        let now = (self.clock)();
        self.persons.sweep(now)?;
        for token in earlier {
            self.persons.remove(token)?;
        }
        self.persons.create(&Person {
            issuer: self.config.issuer.clone(),
            subject,
            expires: now.saturating_add(self.config.session_seconds),
        })
    }
}

fn time(seconds: u64) -> DateTime<Utc> {
    i64::try_from(seconds)
        .ok()
        .and_then(|s| DateTime::from_timestamp(s, 0))
        .unwrap_or(DateTime::<Utc>::MAX_UTC)
}

/// The group may read it, as with credentials handed over by a service manager.
fn client_secret(path: &Path) -> io::Result<ClientSecret> {
    let mut file = File::open(path)?;
    let about = file.metadata()?;
    if !about.is_file() || about.mode() & 0o037 != 0 || about.len() > 4096 {
        return Err(io::Error::other(
            "a small regular file that others cannot read or write",
        ));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let secret = text.trim_end_matches(['\r', '\n']);
    if secret.trim().is_empty() {
        return Err(io::Error::other("empty"));
    }
    Ok(ClientSecret::new(secret.to_owned()))
}

/// What the issuer sends back. A repeated field is refused.
#[derive(Deserialize)]
struct Answer {
    code: Option<String>,
    state: Option<String>,
    iss: Option<String>,
    error: Option<String>,
}

pub fn routes(signin: SignIn) -> Router {
    Router::new()
        .route(SIGN_IN, get(begin))
        .route(CALLBACK, get(finish))
        .route(SIGN_OUT, post(end))
        .with_state(signin)
}

async fn begin(State(signin): State<SignIn>) -> Response {
    signin.0.begin().await.unwrap_or_else(page)
}

async fn finish(
    State(signin): State<SignIn>,
    headers: HeaderMap,
    answer: Result<Query<Answer>, QueryRejection>,
) -> Response {
    match answer {
        Ok(Query(answer)) => signin.0.finish(&headers, answer).await.unwrap_or_else(page),
        Err(_) => page(Refusal::SignIn("answer of the issuer")),
    }
}

/// Works without a live session too, so the browser always gets rid of it.
async fn end(State(signin): State<SignIn>, headers: HeaderMap) -> Result<Response, Refusal> {
    if !signin.origin(&headers)? {
        return Err(Refusal::WrongOrigin);
    }
    let tokens = cookies(&headers, SESSION_COOKIE)?;
    let inner = Arc::clone(&signin.0);
    tokio::task::spawn_blocking(move || {
        tokens
            .iter()
            .try_for_each(|token| inner.persons.remove(token).map(drop))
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
