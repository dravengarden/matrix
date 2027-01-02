//! Turns an HTTP request into who is asking. Persons sign in with OpenID
//! Connect and hold a session cookie; agents and the CLI hold a credential of
//! their own. Neither can become the other.
//!
//! ```no_run
//! # use axum::Router;
//! # #[derive(Clone)] enum Caller { Person(String), Agent(String) }
//! # fn host(config: signin::Config, api: Router) -> Result<Router, signin::Error> {
//! let signin = signin::SignIn::open(config)?;
//! let app = signin
//!     .protect(api, |who| match who {
//!         signin::Who::Person { subject } => Caller::Person(subject),
//!         signin::Who::AgentSession { session } => Caller::Agent(session),
//!     })
//!     .merge(signin.routes());
//! # Ok(app) }
//! ```
#[allow(dead_code)] // Shared generator includes input helpers for optional fields.
mod generated;
mod issuer;
mod oidc;
#[cfg(feature = "simulated")]
pub mod simulated;
mod store;

use axum::{
    Router,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use std::{fmt, path::PathBuf, sync::Arc};

pub use store::{Credentials, Secret};

/// Starts a sign-in when the browser opens it.
pub const SIGN_IN: &str = "/auth/sign-in";
/// The return address registered at the issuer is `public_origin` + this path.
pub const CALLBACK: &str = "/auth/callback";
/// `POST` ends the session of this browser.
pub const SIGN_OUT: &str = "/auth/sign-out";

const SESSION_COOKIE: &str = "__Host-session";

/// Only the selected registration reaches the host and session store.
#[derive(Clone, Debug)]
pub enum Registration {
    V4 {
        account_epoch: u64,
        key_generation: u64,
        capability_generation: u64,
    },
    V1 {
        kid: String,
        callback_uri: String,
    },
}

#[derive(Clone, Debug)]
pub struct Config {
    pub registration: Registration,
    pub issuer: String,
    pub client_id: String,
    pub client_secret_file: PathBuf,
    /// Scheme and host as the browser sees them, without a trailing slash.
    pub public_origin: String,
    /// The only subject that may become a person here.
    pub owner: String,
    /// Fixed lifetime of a person's session; use does not extend it.
    pub session_seconds: u64,
    /// Private directory for digests. It never holds a usable credential.
    pub state_dir: PathBuf,
}

// Decode each registration independently so a staged or retired profile
// cannot keep the selected one from starting.
#[derive(Deserialize)]
#[serde(untagged)]
enum Field<T> {
    Valid(T),
    Invalid(serde::de::IgnoredAny),
}

fn selected<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Ok(match Field::deserialize(d)? {
        Field::Valid(value) => Some(value),
        Field::Invalid(_) => None,
    })
}

fn default_protocol() -> generated::Protocol {
    generated::Protocol::V4
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    public_origin: String,
    owner: String,
    session_seconds: u64,
    state_dir: PathBuf,
    #[serde(default = "default_protocol")]
    protocol: generated::Protocol,
    #[serde(default, deserialize_with = "selected")]
    issuer: Option<String>,
    #[serde(default, deserialize_with = "selected")]
    client_id: Option<String>,
    #[serde(default, deserialize_with = "selected")]
    account_epoch: Option<u64>,
    #[serde(default, deserialize_with = "selected")]
    key_generation: Option<u64>,
    #[serde(default, deserialize_with = "selected")]
    capability_generation: Option<u64>,
    #[serde(default, deserialize_with = "selected")]
    client_secret_file: Option<PathBuf>,
    #[serde(default, deserialize_with = "selected")]
    v1_profile: Option<generated::V1Profile>,
    #[serde(default, deserialize_with = "selected")]
    v1_seed_file: Option<PathBuf>,
}

// Derived struct decoders also accept positional arrays. Admit only a map
// and let Settings check field names and duplicates on the original input.
impl<'de> Deserialize<'de> for Config {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = Config;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a sign-in settings object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Config, A::Error> {
                let settings =
                    Settings::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Config::try_from(settings).map_err(serde::de::Error::custom)
            }
        }
        d.deserialize_map(Object)
    }
}

impl TryFrom<Settings> for Config {
    type Error = &'static str;

    fn try_from(s: Settings) -> Result<Self, Self::Error> {
        let (issuer, client_id, client_secret_file, registration) = match s.protocol {
            generated::Protocol::V4 => (
                s.issuer.ok_or("issuer")?,
                s.client_id.ok_or("client_id")?,
                s.client_secret_file.ok_or("client_secret_file")?,
                Registration::V4 {
                    account_epoch: s.account_epoch.ok_or("account_epoch")?,
                    key_generation: s.key_generation.ok_or("key_generation")?,
                    capability_generation: s
                        .capability_generation
                        .ok_or("capability_generation")?,
                },
            ),
            generated::Protocol::V1 => {
                let profile = s.v1_profile.ok_or("v1_profile")?;
                if profile.subject != s.owner {
                    return Err("v1_profile.subject must match owner");
                }
                (
                    profile.issuer,
                    profile.principal_id,
                    s.v1_seed_file.ok_or("v1_seed_file")?,
                    Registration::V1 {
                        kid: profile.kid,
                        callback_uri: profile.callback_uri,
                    },
                )
            }
        };
        Ok(Self {
            registration,
            issuer,
            client_id,
            client_secret_file,
            public_origin: s.public_origin,
            owner: s.owner,
            state_dir: s.state_dir,
            session_seconds: s.session_seconds,
        })
    }
}

/// The verified asker. An agent stays an agent, whoever it works for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    Person { subject: String },
    AgentSession { session: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing was presented.
    NoCredential,
    /// Unknown, expired, revoked, malformed or ambiguous.
    BadCredential,
    WrongOrigin,
    /// The step of a sign-in that failed.
    SignIn(&'static str),
    /// Could not be checked. Never treated as signed in.
    Unavailable(&'static str),
}

impl Refusal {
    fn parts(self) -> (StatusCode, &'static str, &'static str) {
        match self {
            Self::NoCredential => (StatusCode::UNAUTHORIZED, "caller", "sign-in required"),
            Self::BadCredential => (
                StatusCode::UNAUTHORIZED,
                "caller",
                "exactly one valid credential",
            ),
            Self::WrongOrigin => (StatusCode::FORBIDDEN, "origin", "the service's own origin"),
            Self::SignIn(step) => (StatusCode::UNAUTHORIZED, "sign-in", step),
            Self::Unavailable(what) => (StatusCode::SERVICE_UNAVAILABLE, "sign-in", what),
        }
    }
}

/// The shape of the contract's `Problem`.
impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, field, rule) = self.parts();
        let body =
            serde_json::json!({"tag": "error", "field": field, "rule": rule, "value": "refused"});
        (
            status,
            [
                (header::CONTENT_TYPE, "application/json"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            body.to_string(),
        )
            .into_response()
    }
}

/// A configuration or storage fault, for the operator. Holds no secret.
#[derive(Debug)]
pub struct Error(String);

impl Error {
    fn new(field: &str, rule: impl fmt::Display) -> Self {
        Self(format!("{field}: {rule}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[derive(Clone)]
pub struct SignIn(Arc<oidc::Inner>, Arc<[String]>);

impl Config {
    pub fn check_origins(&self, additional: &[String]) -> Result<(), Error> {
        let mut seen = std::collections::HashSet::new();
        for value in std::iter::once(&self.public_origin).chain(additional) {
            let origin = url::Url::parse(value).map_err(|e| Error::new("public_origin", e))?;
            if origin.scheme() != "https"
                || value.contains('*')
                || origin.origin().ascii_serialization() != *value
                || !seen.insert(value)
            {
                return Err(Error::new(
                    "public_origin",
                    "distinct https origins without paths or wildcards",
                ));
            }
        }
        Ok(())
    }
}

impl SignIn {
    /// Checks the configuration. Does not contact the issuer, so agents work
    /// while it is away.
    pub fn open(config: Config) -> Result<Self, Error> {
        #[cfg(feature = "simulated")]
        if let Some(fetch) = simulated::issuer(&config.state_dir) {
            return Self::with(config, fetch, Arc::new(oidc::unix_now));
        }
        Self::with(config, issuer::https(true)?, Arc::new(oidc::unix_now))
    }

    fn with(config: Config, fetch: issuer::Fetch, clock: oidc::Clock) -> Result<Self, Error> {
        Ok(Self(
            Arc::new(oidc::Inner::new(config, fetch, clock)?),
            Arc::default(),
        ))
    }

    /// All names share the issuer registration and its sign-in budget.
    pub fn with_origins(mut self, additional: Vec<String>) -> Result<Self, Error> {
        self.0.config.check_origins(&additional)?;
        self.1 = additional.into();
        Ok(self)
    }

    /// The outer HTTP boundary always requires exactly one configured Host.
    pub fn accepts_host(&self, headers: &HeaderMap) -> bool {
        headers.contains_key(header::HOST) && self.address(headers).is_ok()
    }

    fn address(&self, headers: &HeaderMap) -> Result<&str, Refusal> {
        let mut hosts = headers.get_all(header::HOST).iter();
        let primary = &self.0.config.public_origin;
        match (hosts.next(), hosts.next()) {
            // Single-origin embeddings can supply only the Origin header.
            (None, None) if self.1.is_empty() => Ok(primary),
            (Some(host), None) => std::iter::once(primary)
                .chain(self.1.iter())
                .find(|s| {
                    host.as_bytes()
                        .eq_ignore_ascii_case(&s.as_bytes()["https://".len()..])
                })
                .map(String::as_str)
                .ok_or(Refusal::WrongOrigin),
            _ => Err(Refusal::WrongOrigin),
        }
    }

    /// The signed-in browsers, for a host that answers reads from a copy.
    pub fn grants(&self) -> std::io::Result<Vec<(String, String)>> {
        self.0.persons.grants()
    }

    /// On such a host: what the service that decides has.
    pub fn copy_grant(&self, name: &str, text: Option<&str>) -> std::io::Result<()> {
        self.0.persons.copy(name, text)
    }

    /// On such a host: the sessions that ended here and that the service which
    /// decides must still hear of, by their names in `grants`.
    pub fn left(&self) -> std::io::Result<Vec<String>> {
        self.0.persons.left(self.0.now())
    }

    /// At that service.
    pub fn end_left(&self, names: &[String]) -> std::io::Result<()> {
        self.0.persons.end(names)
    }

    /// Issue and revoke credentials of agents and the CLI.
    pub fn credentials(&self) -> &Credentials {
        &self.0.credentials
    }

    /// The only decision about who asks. Only method and headers count, never
    /// anything the request says about itself.
    pub fn identify(&self, method: &Method, headers: &HeaderMap) -> Result<Who, Refusal> {
        let own_origin = self.origin(headers)?;
        let sessions = cookies(headers, SESSION_COOKIE)?;
        let mut bearers = headers.get_all(header::AUTHORIZATION).iter();
        match (bearers.next(), bearers.next(), sessions.as_slice()) {
            (None, None, []) => Err(Refusal::NoCredential),
            (Some(value), None, []) => {
                let token = value
                    .to_str()
                    .ok()
                    .and_then(|v| v.strip_prefix("Bearer "))
                    .ok_or(Refusal::BadCredential)?;
                let session = self.0.credentials.check(token)?;
                Ok(Who::AgentSession { session })
            }
            (None, None, [token]) => {
                // A browser sends the cookie by itself, so it must also prove
                // that the service's own page asked.
                let reads = matches!(*method, Method::GET | Method::HEAD)
                    && !headers.contains_key(header::UPGRADE);
                if !reads && !own_origin {
                    return Err(Refusal::WrongOrigin);
                }
                let subject = self.0.person(self.address(headers)?, token)?.subject;
                Ok(Who::Person { subject })
            }
            _ => Err(Refusal::BadCredential),
        }
    }

    /// False without an `Origin`; any other origin is refused.
    fn origin(&self, headers: &HeaderMap) -> Result<bool, Refusal> {
        let address = self.address(headers)?;
        let mut origins = headers.get_all(header::ORIGIN).iter();
        match (origins.next(), origins.next()) {
            (None, _) => Ok(false),
            (Some(one), None) if one.as_bytes() == address.as_bytes() => Ok(true),
            _ => Err(Refusal::WrongOrigin),
        }
    }

    /// Refuses every request without a verified asker, and gives the others
    /// `caller(who)` as a request extension. Routes added later are not covered.
    pub fn protect<C>(&self, router: Router, caller: fn(Who) -> C) -> Router
    where
        C: Clone + Send + Sync + 'static,
    {
        let signin = self.clone();
        router.layer(middleware::from_fn(
            move |mut request: Request, next: Next| {
                let who = signin.identify(request.method(), request.headers());
                async move {
                    match who {
                        Ok(who) => {
                            request.extensions_mut().insert(caller(who));
                            next.run(request).await
                        }
                        Err(refusal) => refusal.into_response(),
                    }
                }
            },
        ))
    }

    /// Sign-in, callback and sign-out. Merge them outside `protect`.
    pub fn routes(&self) -> Router {
        oidc::routes(self.clone())
    }
}

/// Every value of one cookie name; the caller decides about more than one.
/// Only this name is decoded: a page of a neighbour name can add cookies of its
/// own, with any bytes in them.
fn cookies(headers: &HeaderMap, name: &str) -> Result<Vec<String>, Refusal> {
    let mut found = Vec::new();
    for header in headers.get_all(header::COOKIE) {
        for pair in header.as_bytes().split(|byte| *byte == b';') {
            let Some(end) = pair.iter().position(|byte| *byte == b'=') else {
                continue;
            };
            if pair[..end].trim_ascii() == name.as_bytes() {
                let value = pair[end + 1..].trim_ascii();
                if !value.is_ascii() {
                    return Err(Refusal::BadCredential);
                }
                found.push(String::from_utf8_lossy(value).into_owned());
            }
        }
    }
    Ok(found)
}

/// `__Host-` makes the browser insist on Secure, this host only and the whole
/// path. Lax, because the way back from the issuer is a cross-site navigation.
fn set_cookie(name: &'static str, value: &str, seconds: u64) -> Result<HeaderValue, Refusal> {
    let age = i64::try_from(seconds).map_err(|_| Refusal::Unavailable("cookie lifetime"))?;
    let cookie = cookie::Cookie::build((name, value))
        .path("/")
        .secure(true)
        .http_only(true)
        .same_site(cookie::SameSite::Lax)
        .max_age(cookie::time::Duration::seconds(age))
        .build();
    HeaderValue::from_str(&cookie.to_string()).map_err(|_| Refusal::Unavailable("cookie"))
}

#[cfg(test)]
mod tests;
