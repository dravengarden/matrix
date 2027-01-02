//! The issuer's side of a sign-in: pushed request, code for ID token, and the
//! checks of that token. Signatures, keys and token rules are the work of the
//! issuer's own client library.
use crate::{CALLBACK, Config, Error, Refusal, Registration, store::random};
use axum::http::{Method, Request, Response, header};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use cardea_core::{
    installation::STANDARD_ISSUER,
    kernel_v4::{ids::request_or_digest, machine},
};
use cardea_oidc_client::{
    oidc::{client_assertion, verify_id_token},
    v4::{
        HybridJwksSet, PrincipalBinding, V4_CLOCK_SKEW_SECS, V4_KEY_ALG,
        core_hybrid::{SEED_LEN, SigningKey, SigningSet},
        sign_cardea_assertion, validate_v4_jwks_url, verify_v4_id_token,
    },
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
    pin::Pin,
    time::Duration,
};
use zeroize::Zeroizing;

const MAX_BODY: usize = 64 * 1024;
const REQUEST_URI: &str = "urn:ietf:params:oauth:request_uri:";
const FORM: &str = "application/x-www-form-urlencoded";
const ASSERTION: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";
/// The issuer signs a form in this one spelling only.
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub type Fetched = Pin<Box<dyn Future<Output = io::Result<Response<Vec<u8>>>> + Send>>;
/// The only way out to the issuer.
pub type Fetch = Box<dyn Fn(Request<Vec<u8>>) -> Fetched + Send + Sync>;

/// No redirects, a time limit and a size limit. `only` is off in a test that
/// has no certificate.
pub fn https(only: bool) -> Result<Fetch, Error> {
    let client = net::client(None)
        .https_only(only)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| Error::new("https", e))?;
    Ok(Box::new(move |request| {
        let client = client.clone();
        let exchange = async move {
            let request = reqwest::Request::try_from(request).map_err(io::Error::other)?;
            let mut answer = client.execute(request).await.map_err(io::Error::other)?;
            let mut body = Vec::new();
            while let Some(chunk) = answer.chunk().await.map_err(io::Error::other)? {
                if body.len() + chunk.len() > MAX_BODY {
                    return Err(io::Error::other("answer too large"));
                }
                body.extend_from_slice(&chunk);
            }
            let mut response = Response::new(body);
            *response.status_mut() = answer.status();
            *response.headers_mut() = answer.headers().clone();
            Ok(response)
        };
        Box::pin(async {
            let answer = clock::timeout(Duration::from_secs(10), exchange).await;
            answer.unwrap_or_else(|late| Err(io::Error::other(late)))
        })
    }))
}

/// What the service keeps of one started sign-in until the callback.
pub struct Started {
    pub state: String,
    callback: String,
    nonce: String,
    verifier: String,
    /// The issuer's name for this sign-in; its ID token repeats it.
    request: String,
    at: i64,
}

enum Key {
    V1(Box<machine::SigningKey>),
    V4 {
        key: Box<SigningKey>,
        account_epoch: u64,
        key_generation: u64,
        capability_generation: u64,
    },
}

pub struct Issuer {
    name: String,
    callback: String,
    owner: String,
    client_id: String,
    key: Key,
    fetch: Fetch,
}

#[derive(Deserialize)]
struct Pushed {
    request_uri: String,
}

#[derive(Deserialize)]
struct Tokens {
    id_token: String,
}

impl Issuer {
    pub fn new(config: &Config, fetch: Fetch) -> Result<Self, Error> {
        let key = match &config.registration {
            Registration::V1 { kid, callback_uri } => {
                if config.issuer != STANDARD_ISSUER
                    || *callback_uri != format!("{}{CALLBACK}", config.public_origin)
                {
                    return Err(Error::new("v1_profile", "registered issuer and callback"));
                }
                let text = private_file(&config.client_secret_file)
                    .map_err(|e| Error::new("v1_seed_file", e))?;
                let seed = Zeroizing::new(
                    request_or_digest(text.strip_suffix('\n').unwrap_or(&text)).map_err(|_| {
                        Error::new("v1_seed_file", "32 bytes in unpadded base64url")
                    })?,
                );
                let key = machine::SigningKey::from_seed(&seed);
                if *seed == [0; 32] || key.public_key().key_id() != *kid {
                    return Err(Error::new("v1_seed_file", "a seed matching v1_profile.kid"));
                }
                Key::V1(Box::new(key))
            }
            Registration::V4 {
                account_epoch,
                key_generation,
                capability_generation,
            } => {
                let origin = config
                    .issuer
                    .strip_suffix("/oauth2/v4")
                    .ok_or_else(|| Error::new("issuer", "https://name/oauth2/v4"))?;
                validate_v4_jwks_url(&format!("{}/jwks", config.issuer), origin, SigningSet::Id)
                    .map_err(|_| Error::new("issuer", "https://name/oauth2/v4"))?;
                Key::V4 {
                    key: client_key(config).map_err(|e| Error::new("client_secret_file", e))?,
                    account_epoch: *account_epoch,
                    key_generation: *key_generation,
                    capability_generation: *capability_generation,
                }
            }
        };
        let this = Self {
            name: config.issuer.clone(),
            callback: format!("{}{CALLBACK}", config.public_origin),
            owner: config.owner.clone(),
            client_id: config.client_id.clone(),
            key,
            fetch,
        };
        // Signing once here finds a client_id that the issuer cannot know.
        this.signed("/token", vec![], 0)
            .map_err(|_| Error::new("client_id", "as given by the issuer"))?;
        Ok(this)
    }

    /// Tells the issuer about a new sign-in. Gives the address for the browser.
    pub async fn push(&self, now: u64, origin: &str) -> Result<(String, Started), Refusal> {
        let failed = || Refusal::Unavailable("issuer");
        let [state, nonce, verifier] =
            [random(), random(), random()].map(|r| r.map_err(|_| failed()));
        let (state, nonce, verifier) = (state?, nonce?, verifier?);
        let at = i64::try_from(now).map_err(|_| failed())?;
        let callback = format!("{origin}{CALLBACK}");
        if matches!(self.key, Key::V1(_)) && callback != self.callback {
            return Err(Refusal::WrongOrigin);
        }
        let fields = vec![
            ("client_id", self.client_id.as_str()),
            (
                "code_challenge",
                &URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier)),
            ),
            ("code_challenge_method", "S256"),
            ("nonce", &nonce),
            ("redirect_uri", &callback),
            ("response_type", "code"),
            ("scope", "openid"),
            ("state", &state),
        ]
        .into_iter()
        .map(|(name, value)| (name, value.to_owned()))
        .collect();
        let pushed: Pushed = self.post("/par", fields, at).await.map_err(|_| failed())?;
        let request = pushed
            .request_uri
            .strip_prefix(REQUEST_URI)
            .ok_or_else(failed)?
            .to_owned();
        if matches!(self.key, Key::V1(_)) && request_or_digest(&request).is_err() {
            return Err(failed());
        }
        let address = format!(
            "{}/authorize?client_id={}&request_uri={}",
            self.name,
            escaped(&self.client_id),
            escaped(&pushed.request_uri)
        );
        let started = Started {
            callback,
            state,
            nonce,
            verifier,
            request,
            at,
        };
        Ok((address, started))
    }

    /// The verified subject, which is always the owner. `clock` is read again
    /// after the issuer's answers.
    pub async fn exchange(
        &self,
        code: String,
        started: Started,
        clock: impl Fn() -> u64,
    ) -> Result<(String, u64), Refusal> {
        let now = || i64::try_from(clock()).map_err(|_| Refusal::Unavailable("clock"));
        let fields = vec![
            ("client_id", self.client_id.clone()),
            ("code", code),
            ("code_verifier", started.verifier),
            ("grant_type", "authorization_code".to_owned()),
            ("redirect_uri", started.callback),
        ];
        let tokens: Tokens = self
            .post("/token", fields, now()?)
            .await
            .map_err(|_| Refusal::SignIn("code"))?;
        // Always the issuer's present keys.
        let url = format!("{}/jwks", self.name);
        let request = Request::builder()
            .uri(&url)
            .body(Vec::new())
            .map_err(|_| Refusal::Unavailable("issuer keys"))?;
        let raw = self
            .send(request)
            .await
            .map_err(|_| Refusal::Unavailable("issuer keys"))?;
        let (subject, auth_time) = match self.key {
            Key::V1(_) => {
                let claims = verify_id_token(
                    &tokens.id_token,
                    &url,
                    &raw,
                    &self.client_id,
                    Some(&started.nonce),
                    now()?,
                )
                .map_err(|_| Refusal::SignIn("ID token"))?;
                (claims.sub, claims.auth_time)
            }
            Key::V4 { .. } => {
                let keys = std::str::from_utf8(&raw)
                    .ok()
                    .and_then(|body| HybridJwksSet::parse(body, SigningSet::Id).ok())
                    .ok_or(Refusal::Unavailable("issuer keys"))?;
                let claims = verify_v4_id_token(
                    &tokens.id_token,
                    &keys,
                    &self.name,
                    &self.client_id,
                    &started.nonce,
                    now()?,
                )
                .map_err(|_| Refusal::SignIn("ID token"))?;
                if claims.request_id != started.request {
                    return Err(Refusal::SignIn("another sign-in"));
                }
                (claims.sub, claims.auth_time)
            }
        };
        if auth_time.saturating_add(V4_CLOCK_SKEW_SECS) < started.at {
            return Err(Refusal::SignIn("another sign-in"));
        }
        if subject != self.owner {
            return Err(Refusal::SignIn("not the owner"));
        }
        let approved = u64::try_from(auth_time).map_err(|_| Refusal::SignIn("ID token"))?;
        Ok((subject, approved))
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        fields: Vec<(&str, String)>,
        now: i64,
    ) -> io::Result<T> {
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("{}{path}", self.name))
            .header(header::CONTENT_TYPE, FORM)
            .body(self.signed(path, fields, now)?.into_bytes())
            .map_err(io::Error::other)?;
        Ok(serde_json::from_slice(&self.send(request).await?)?)
    }

    async fn send(&self, request: Request<Vec<u8>>) -> io::Result<Vec<u8>> {
        let response = (self.fetch)(request).await?;
        let json = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .is_some_and(|kind| {
                kind.trim().eq_ignore_ascii_case("application/json")
                    || kind.trim().eq_ignore_ascii_case("application/jwk-set+json")
            });
        if response.status().is_success() && json {
            Ok(response.into_body())
        } else {
            Err(io::Error::other("refused by the issuer"))
        }
    }

    /// The form in the order the issuer demands, with our signature over it.
    fn signed(&self, path: &str, mut fields: Vec<(&str, String)>, now: i64) -> io::Result<String> {
        fields.push(("client_assertion_type", ASSERTION.to_owned()));
        fields.sort_unstable();
        let form = fields
            .iter()
            .map(|(name, value)| format!("{name}={}", escaped(value)))
            .collect::<Vec<_>>()
            .join("&");
        let mut id = [0; 16];
        ids::fill(&mut id).map_err(io::Error::other)?;
        let assertion = match &self.key {
            Key::V1(key) => client_assertion(key, &self.client_id, id, now),
            Key::V4 {
                key,
                account_epoch,
                key_generation,
                capability_generation,
            } => {
                let mut hedge = [0; 32];
                ids::fill(&mut hedge).map_err(io::Error::other)?;
                let binding = PrincipalBinding {
                    principal_id: &self.client_id,
                    key_generation: *key_generation,
                    capability_generation: *capability_generation,
                    account_epoch: *account_epoch,
                };
                sign_cardea_assertion(
                    key,
                    Some(binding),
                    "POST",
                    &format!("{}{path}", self.name),
                    form.as_bytes(),
                    id,
                    now,
                    &hedge,
                )
            }
        }
        .map_err(|_| io::Error::other("client assertion"))?;
        Ok(format!("{form}&client_assertion={assertion}"))
    }
}

fn escaped(value: &str) -> String {
    utf8_percent_encode(value, ESCAPED).to_string()
}

/// The file that the issuer's command line writes when an app is registered.
#[derive(Deserialize)]
struct Exported {
    principal_id: String,
    key_alg: String,
    key_id: String,
    issuer: String,
    private_key_hex: Zeroizing<String>,
}

fn client_key(config: &Config) -> io::Result<Box<SigningKey>> {
    let text = private_file(&config.client_secret_file)?;
    // The decoder's message could quote the file.
    let exported: Exported =
        serde_json::from_str(&text).map_err(|_| io::Error::other("not an exported key"))?;
    if exported.principal_id != config.client_id || exported.issuer != config.issuer {
        return Err(io::Error::other("of another client_id or issuer"));
    }
    let hex = exported.private_key_hex.as_bytes();
    let mut seed = Zeroizing::new([0; SEED_LEN]);
    if exported.key_alg != V4_KEY_ALG || hex.len() != 2 * SEED_LEN {
        return Err(io::Error::other("another kind of key"));
    }
    for (byte, pair) in seed.iter_mut().zip(hex.chunks(2)) {
        *byte = std::str::from_utf8(pair)
            .ok()
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .ok_or_else(|| io::Error::other("a damaged key"))?;
    }
    let key = Box::new(SigningKey::from_seed(&seed));
    if key.key_id() != exported.key_id {
        return Err(io::Error::other("a damaged key"));
    }
    Ok(key)
}

/// The group may read it, as with credentials handed over by a service manager.
fn private_file(path: &Path) -> io::Result<Zeroizing<String>> {
    let mut file = File::open(path)?;
    let about = file.metadata()?;
    if !about.is_file() || about.mode() & 0o037 != 0 || about.len() > 4096 {
        return Err(io::Error::other(
            "a small regular file that others cannot read or write",
        ));
    }
    let mut text = Zeroizing::new(String::with_capacity(4096));
    file.read_to_string(&mut text)?;
    Ok(text)
}
