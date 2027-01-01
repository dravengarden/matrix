use super::*;
use crate::issuer::https;
use axum::{Extension, body::Body, routing::any};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use cardea_core::kernel_v4::{
    assertion_v5::SignedRequest,
    grants::{CapabilityV5, GrantV5},
    hybrid::{KeyAlg, PublicJwk, PublicKey, SEED_LEN, SigningKey, SigningSet, sign_jws},
    principal::{Bindings, PrincipalKind, PrincipalStatus},
    principal_v5::PrincipalV5,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tower::ServiceExt;

/// The library signs for the real issuer's name only. Nothing here can reach
/// it: every request ends in `Fake::answer`.
const ISSUER: &str = cardea_oidc_client::v4::V4_ISSUER;
const ORIGIN: &str = "https://service.test";
const OWNER: &str = "owner-1";
const CLIENT: &str = "AQEBAQEBAQEBAQEBAQEBAQ";
const DAY: u64 = 24 * 3600;
/// After this the service may start sign-ins again.
const WINDOW: u64 = 320;

/// An exported key of nobody, for tests here and in the host program.
fn exported() -> serde_json::Value {
    let mut file: serde_json::Value =
        serde_json::from_str(include_str!("../testdata/client.json")).unwrap();
    file["issuer"] = ISSUER.into();
    file
}

fn key(n: u8) -> SigningKey {
    let mut seed = [n; SEED_LEN];
    seed[0] ^= 0x80;
    SigningKey::from_seed(&seed)
}

fn public(key: &SigningKey) -> PublicKey {
    PublicKey::from_bytes(KeyAlg::Ed25519MlDsa65, key.public_key()).unwrap()
}

/// What the issuer will put into the next ID token. `None` is the right value.
#[derive(Clone)]
struct Token {
    issuer: Option<&'static str>,
    audience: Option<&'static str>,
    subject: &'static str,
    nonce: Option<&'static str>,
    request: Option<String>,
    issued: i64,
    expires: i64,
    approved: i64,
    key: u8,
    kind: &'static str,
    algorithm: Option<&'static str>,
    absent: bool,
}

impl Default for Token {
    fn default() -> Self {
        Self {
            issuer: None,
            audience: None,
            subject: OWNER,
            nonce: None,
            request: None,
            issued: 0,
            expires: 300,
            approved: 0,
            key: 10,
            kind: SigningSet::Id.typ(),
            algorithm: None,
            absent: false,
        }
    }
}

type Form = HashMap<String, String>;

struct Fake {
    now: AtomicU64,
    down: Mutex<bool>,
    published: Mutex<u8>,
    status: Mutex<u16>,
    principal: Mutex<PrincipalV5>,
    /// By request ID: the pushed form and the time.
    pushed: Mutex<HashMap<String, (Form, u64)>>,
    codes: Mutex<HashMap<String, (String, Token)>>,
    seen: Mutex<Vec<String>>,
    proofs: Mutex<HashSet<String>>,
}

impl Fake {
    fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    fn signed_now(&self) -> i64 {
        i64::try_from(self.now()).unwrap()
    }

    fn answer(
        &self,
        request: &axum::http::Request<Vec<u8>>,
    ) -> io::Result<axum::http::Response<Vec<u8>>> {
        let uri = request.uri().to_string();
        self.seen.lock().unwrap().push(uri.clone());
        if *self.down.lock().unwrap() {
            return Err(io::Error::other("down"));
        }
        let body = match uri.strip_prefix(ISSUER).unwrap() {
            "/par" => self.push(self.form(request, "/oauth2/v4/par", 10)),
            "/token" => self.token(&self.form(request, "/oauth2/v4/token", 7)),
            "/jwks" => {
                let key = public(&key(*self.published.lock().unwrap()));
                Some(serde_json::json!({"keys": [PublicJwk::new(&key)]}))
            }
            other => panic!("unexpected {other}"),
        };
        let good = *self.status.lock().unwrap();
        let status = if body.is_some() { good } else { 400 };
        Ok(axum::http::Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.unwrap_or_default().to_string().into_bytes())
            .unwrap())
    }

    /// Judged by the issuer's own code: form, signature, app and counters.
    fn form(&self, request: &axum::http::Request<Vec<u8>>, path: &str, fields: usize) -> Form {
        let uri = request.uri().to_string();
        let kind = request.headers()[header::CONTENT_TYPE].to_str().unwrap();
        let signed = SignedRequest::form(path, &uri, kind, request.body()).unwrap();
        let principal = self.principal.lock().unwrap();
        let app = principal.authenticate(true).unwrap();
        let proof = signed.principal(&app, 5, self.signed_now()).unwrap();
        assert!(self.proofs.lock().unwrap().insert(proof.jti));
        let form: Form = url::form_urlencoded::parse(request.body())
            .into_owned()
            .collect();
        assert_eq!(form.len(), fields);
        assert_eq!(form["client_id"], CLIENT);
        assert!(principal.callbacks.contains(&form["redirect_uri"]));
        form
    }

    fn push(&self, form: Form) -> Option<serde_json::Value> {
        assert_eq!(form["response_type"], "code");
        assert_eq!(form["scope"], "openid");
        assert_eq!(form["code_challenge_method"], "S256");
        assert!(form["state"].len() == 43 && form["nonce"].len() == 43);
        assert_ne!(form["state"], form["nonce"]);
        let mut pushed = self.pushed.lock().unwrap();
        let now = self.now();
        let waiting = pushed.values().filter(|(_, at)| at + 300 > now).count();
        assert!(waiting < 5, "the issuer would lock the service out");
        let id = store::random().unwrap();
        pushed.insert(id.clone(), (form, now));
        let uri = format!("urn:ietf:params:oauth:request_uri:{id}");
        Some(serde_json::json!({"request_uri": uri, "expires_in": 300}))
    }

    fn token(&self, form: &Form) -> Option<serde_json::Value> {
        assert_eq!(form["grant_type"], "authorization_code");
        let (id, token) = self.codes.lock().unwrap().remove(&form["code"])?;
        let pushed = self.pushed.lock().unwrap()[&id].0.clone();
        assert_eq!(form["redirect_uri"], pushed["redirect_uri"]);
        use sha2::Digest;
        let challenge = URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(&form["code_verifier"]));
        assert_eq!(challenge, pushed["code_challenge"]);
        let mut body = serde_json::json!({
            "access_token": "unused", "token_type": "PoP", "expires_in": 300,
        });
        if !token.absent {
            body["id_token"] = self.sign(token, id, &pushed["nonce"]).into();
        }
        Some(body)
    }

    fn sign(&self, token: Token, id: String, nonce: &str) -> String {
        let now = self.signed_now();
        let claims = serde_json::json!({
            "iss": token.issuer.unwrap_or(ISSUER),
            "sub": token.subject,
            "aud": token.audience.unwrap_or(CLIENT),
            "iat": now + token.issued,
            "exp": now + token.expires,
            "nonce": token.nonce.unwrap_or(nonce),
            "auth_time": now + token.approved,
            "receipt_jti": CLIENT,
            "request_id": token.request.unwrap_or(id),
        });
        let claims = claims.to_string();
        let jws = sign_jws(&key(token.key), token.kind, claims.as_bytes(), &[0; 32]);
        let Some(algorithm) = token.algorithm else {
            return jws;
        };
        let (_, rest) = jws.split_once('.').unwrap();
        let kid = key(token.key).key_id();
        let head = serde_json::json!({"alg": algorithm, "kid": kid, "typ": token.kind});
        format!("{}.{rest}", URL_SAFE_NO_PAD.encode(head.to_string()))
    }
}

struct World {
    issuer: Arc<Fake>,
    dir: tempfile::TempDir,
    signin: SignIn,
}

fn open(issuer: &Arc<Fake>, config: Config) -> Result<SignIn, Error> {
    let (network, clock) = (issuer.clone(), issuer.clone());
    let fetch: issuer::Fetch = Box::new(move |request| {
        let answer = network.answer(&request);
        Box::pin(async move { answer })
    });
    SignIn::with(config, fetch, Arc::new(move || clock.now()))
}

fn config(dir: &tempfile::TempDir) -> Config {
    Config {
        issuer: ISSUER.into(),
        client_id: CLIENT.into(),
        registration: Registration::V4 {
            account_epoch: 5,
            key_generation: 3,
            capability_generation: 2,
        },
        client_secret_file: dir.path().join("secret"),
        public_origin: ORIGIN.into(),
        owner: OWNER.into(),
        session_seconds: DAY,
        state_dir: dir.path().join("state"),
    }
}

/// The registration that this service needs, and nothing more.
fn principal() -> PrincipalV5 {
    let file = exported();
    let seed: Vec<u8> = file["private_key_hex"]
        .as_str()
        .unwrap()
        .as_bytes()
        .chunks(2)
        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
        .collect();
    let key = SigningKey::from_seed(&seed.try_into().unwrap());
    let grant = |capability, scope: Option<&str>| GrantV5 {
        capability,
        audience: ORIGIN.into(),
        scope: scope.map(Into::into),
        limits: None,
    };
    PrincipalV5 {
        id: CLIENT.into(),
        key_alg: KeyAlg::Ed25519MlDsa65.as_str().into(),
        public_key: URL_SAFE_NO_PAD.encode(key.public_key()),
        key_id: key.key_id(),
        kind: PrincipalKind::App,
        status: PrincipalStatus::Active,
        key_generation: 3,
        capability_generation: 2,
        label: "Service".into(),
        group_name: None,
        tags: vec![],
        logo_digest: None,
        launch_url: None,
        callbacks: vec![format!("{ORIGIN}{CALLBACK}")],
        capabilities: vec![
            grant(CapabilityV5::OidcLogin, None),
            grant(CapabilityV5::TokenMint, Some("openid")),
        ],
        bindings: Bindings {
            audience: None,
            paired_brokers: vec![],
            approved_intakes: vec![],
            approved_deposits: vec![],
        },
        catalog_json: None,
        catalog_digest: None,
        revoked_at: None,
        created_at: 1,
        updated_at: 1,
    }
}

fn mode(path: &std::path::Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// A request as a browser or a program would send it.
#[derive(Default)]
struct Ask(Vec<(header::HeaderName, String)>);

impl Ask {
    fn with(mut self, name: header::HeaderName, value: impl Into<String>) -> Self {
        self.0.push((name, value.into()));
        self
    }
    fn session(self, token: &str) -> Self {
        self.with(header::COOKIE, format!("a=b; {SESSION_COOKIE}={token}"))
    }
    fn bearer(self, token: &str) -> Self {
        self.with(header::AUTHORIZATION, format!("Bearer {token}"))
    }
    fn origin(self, origin: &str) -> Self {
        self.with(header::ORIGIN, origin)
    }
    fn headers(self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in self.0 {
            headers.append(name, value.parse().unwrap());
        }
        headers
    }
}

async fn call(app: Router, method: Method, uri: &str, ask: Ask) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    *request.headers_mut() = ask.headers();
    app.oneshot(request).await.unwrap()
}

fn cookie_of(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().unwrap().strip_prefix(&format!("{name}=")))
        .map(|v| v.split(';').next().unwrap().to_owned())
        .next()
}

struct Started {
    cookie: String,
    /// The issuer's ID of the request, and its state.
    request: String,
    state: String,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("secret"), format!("{}\n", exported())).unwrap();
        mode(&dir.path().join("secret"), 0o600);
        let issuer = Arc::new(Fake {
            now: AtomicU64::new(1_800_000_000),
            down: Mutex::new(false),
            published: Mutex::new(10),
            status: Mutex::new(200),
            principal: Mutex::new(principal()),
            pushed: Mutex::default(),
            codes: Mutex::default(),
            seen: Mutex::default(),
            proofs: Mutex::default(),
        });
        let signin = open(&issuer, config(&dir)).unwrap();
        Self {
            issuer,
            dir,
            signin,
        }
    }

    fn reopen(&mut self, change: impl FnOnce(&mut Config)) {
        let mut config = config(&self.dir);
        change(&mut config);
        self.signin = open(&self.issuer, config).unwrap();
    }

    fn pass(&self, seconds: u64) {
        self.issuer.now.fetch_add(seconds, Ordering::SeqCst);
    }

    async fn start(&self) -> Started {
        self.start_at(Ask::default()).await
    }
    async fn start_at(&self, ask: Ask) -> Started {
        let response = call(self.signin.routes(), Method::GET, SIGN_IN, ask).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        let to = url::Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
        assert!(to.as_str().starts_with(&format!("{ISSUER}/authorize?")));
        let query: Form = to.query_pairs().into_owned().collect();
        assert_eq!((query.len(), query["client_id"].as_str()), (2, CLIENT));
        let request = query["request_uri"].rsplit_once(':').unwrap().1.to_owned();
        let state = self.issuer.pushed.lock().unwrap()[&request].0["state"].clone();
        Started {
            cookie: cookie_of(&response, "__Host-sign-in").unwrap(),
            request,
            state,
        }
    }

    /// The owner approves; the browser is sent back with this address.
    fn approve(&self, started: &Started, token: Token) -> String {
        let code = store::random().unwrap();
        let kept = (started.request.clone(), token);
        self.issuer.codes.lock().unwrap().insert(code.clone(), kept);
        callback(&[("code", &code), ("state", &started.state)])
    }

    async fn come_back(&self, uri: &str, cookie: &str) -> Response {
        let ask = Ask::default().with(header::COOKIE, format!("__Host-sign-in={cookie}"));
        call(self.signin.routes(), Method::GET, uri, ask).await
    }

    async fn sign_in(&self) -> String {
        let started = self.start().await;
        let back = self.approve(&started, Token::default());
        let response = self.come_back(&back, &started.cookie).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        cookie_of(&response, SESSION_COOKIE).unwrap()
    }

    fn who(&self, ask: Ask) -> Result<Who, Refusal> {
        self.signin.identify(&Method::GET, &ask.headers())
    }

    fn sessions(&self) -> usize {
        let dir = self.dir.path().join("state/persons");
        fs::read_dir(dir)
            .unwrap()
            .filter(|entry| {
                !entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b".")
            })
            .count()
    }

    fn token_requests(&self) -> usize {
        let seen = self.issuer.seen.lock().unwrap();
        seen.iter().filter(|u| u.ends_with("/token")).count()
    }
}

fn callback(fields: &[(&str, &str)]) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    format!("{CALLBACK}?{query}")
}

fn owner() -> Result<Who, Refusal> {
    Ok(Who::Person {
        subject: OWNER.into(),
    })
}

fn agent(session: &str) -> Result<Who, Refusal> {
    Ok(Who::AgentSession {
        session: session.into(),
    })
}

#[tokio::test]
async fn the_owner_signs_in_and_stays_signed_in_after_a_restart() {
    let mut w = World::new();
    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    let response = w.come_back(&back, &started.cookie).await;
    assert_eq!(response.headers()[header::LOCATION], "/");
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let token = cookie_of(&response, SESSION_COOKIE).unwrap();
    let set = response.headers().get_all(header::SET_COOKIE);
    for (cookie, age) in set.iter().zip(["Max-Age=86400", "Max-Age=0"]) {
        let cookie = cookie.to_str().unwrap();
        for part in ["__Host-", "HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
            assert!(cookie.contains(part), "{cookie}");
        }
        assert!(cookie.contains(age) && !cookie.contains("Domain"));
    }

    assert_eq!(w.who(Ask::default().session(&token)), owner());
    w.reopen(|_| {});
    assert_eq!(w.who(Ask::default().session(&token)), owner());
}

#[tokio::test]
async fn a_callback_that_does_not_belong_to_the_started_sign_in_is_refused() {
    let w = World::new();
    for case in 0..7 {
        w.pass(WINDOW);
        let other = w.start().await;
        let started = w.start().await;
        let good = w.approve(&started, Token::default());
        let state = started.state.as_str();
        let (uri, cookie) = match case {
            0 => (good, "unknown"),
            1 => (good, other.cookie.as_str()),
            2 => (
                callback(&[("code", "code-0"), ("state", "x")]),
                started.cookie.as_str(),
            ),
            3 => (callback(&[("code", "code-0")]), started.cookie.as_str()),
            4 => (
                format!("{good}&iss=https%3A%2F%2Fother.test"),
                started.cookie.as_str(),
            ),
            5 => (
                callback(&[("error", "access_denied"), ("state", state)]),
                started.cookie.as_str(),
            ),
            _ => (format!("{good}&state={state}"), started.cookie.as_str()),
        };
        let response = w.come_back(&uri, cookie).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "case {case}");
        assert_eq!(cookie_of(&response, SESSION_COOKIE), None);
    }
    assert_eq!((w.sessions(), w.token_requests()), (0, 0));
}

#[tokio::test]
async fn a_sign_in_works_once_and_only_for_five_minutes() {
    let w = World::new();
    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    w.pass(299);
    let first = w.come_back(&back, &started.cookie).await;
    assert_eq!(first.status(), StatusCode::SEE_OTHER);
    // Even if the issuer would accept the same code again.
    w.approve(&started, Token::default());
    let again = w.come_back(&back, &started.cookie).await;
    assert_eq!(again.status(), StatusCode::UNAUTHORIZED);
    assert_eq!((w.sessions(), w.token_requests()), (1, 1));

    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    w.pass(300);
    let late = w.come_back(&back, &started.cookie).await;
    assert_eq!(late.status(), StatusCode::UNAUTHORIZED);

    // A wrong answer uses up the sign-in too.
    w.pass(WINDOW);
    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    w.come_back(&callback(&[("state", "x")]), &started.cookie)
        .await;
    let after = w.come_back(&back, &started.cookie).await;
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(w.token_requests(), 1);
}

/// An installed app has no address bar: a refusal leads back into it, with a
/// word it knows, and never to the issuer.
#[tokio::test]
async fn a_refused_sign_in_returns_to_the_app() {
    async fn word(response: Response) -> String {
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        let after = body.split("content=\"0;url=").nth(1).unwrap();
        after.split('"').next().unwrap().to_owned()
    }
    let w = World::new();
    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    let state = back.split("state=").nth(1).unwrap();
    let state = state.split('&').next().unwrap();
    let cancel = format!("{CALLBACK}?error=access_denied&state={state}");
    let cancelled = w.come_back(&cancel, &started.cookie).await;
    assert_eq!(word(cancelled).await, "/?sign-in=cancelled");
    let again = w.come_back(&back, &started.cookie).await;
    assert_eq!(word(again).await, "/?sign-in=expired");
    for _ in 0..2 {
        w.start().await;
    }
    let full = call(w.signin.routes(), Method::GET, SIGN_IN, Ask::default()).await;
    assert_eq!(word(full).await, "/?sign-in=busy");
}

#[tokio::test]
async fn only_a_correct_id_token_of_the_owner_counts() {
    let w = World::new();
    let good = Token::default;
    let bad: Vec<(&str, Token)> = vec![
        (
            "issuer",
            Token {
                issuer: Some("https://other.test/oauth2/v4"),
                ..good()
            },
        ),
        (
            "audience",
            Token {
                audience: Some("AgICAgICAgICAgICAgICAg"),
                ..good()
            },
        ),
        (
            "subject",
            Token {
                subject: "someone",
                ..good()
            },
        ),
        (
            "nonce",
            Token {
                nonce: Some("other"),
                ..good()
            },
        ),
        (
            "another request",
            Token {
                request: Some(URL_SAFE_NO_PAD.encode([7; 32])),
                ..good()
            },
        ),
        (
            "approved before",
            Token {
                approved: -11,
                ..good()
            },
        ),
        (
            "approved later",
            Token {
                approved: 1,
                ..good()
            },
        ),
        (
            "expired",
            Token {
                expires: 0,
                issued: -300,
                approved: -300,
                ..good()
            },
        ),
        (
            "future",
            Token {
                issued: 11,
                ..good()
            },
        ),
        (
            "too long",
            Token {
                expires: 301,
                ..good()
            },
        ),
        ("key", Token { key: 11, ..good() }),
        (
            "another kind",
            Token {
                kind: SigningSet::Access.typ(),
                ..good()
            },
        ),
        (
            "no algorithm",
            Token {
                algorithm: Some("none"),
                ..good()
            },
        ),
        (
            "algorithm",
            Token {
                algorithm: Some("EdDSA"),
                ..good()
            },
        ),
        (
            "absent",
            Token {
                absent: true,
                ..good()
            },
        ),
    ];
    let count = bad.len();
    for (what, token) in bad {
        w.pass(WINDOW);
        let started = w.start().await;
        let back = w.approve(&started, token);
        let response = w.come_back(&back, &started.cookie).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{what}");
        assert_eq!(cookie_of(&response, SESSION_COOKIE), None);
    }
    assert_eq!((w.sessions(), w.token_requests()), (0, count));
    w.pass(WINDOW);
    let started = w.start().await;
    let late = Token {
        approved: -10,
        issued: 10,
        ..good()
    };
    let back = w.approve(&started, late);
    let clocks_apart = w.come_back(&back, &started.cookie).await;
    assert_eq!(clocks_apart.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn only_the_present_keys_of_the_issuer_count() {
    let w = World::new();
    w.sign_in().await;
    *w.issuer.published.lock().unwrap() = 11;
    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    let old_key = w.come_back(&back, &started.cookie).await;
    assert_eq!(old_key.status(), StatusCode::UNAUTHORIZED);
    let started = w.start().await;
    let new = Token {
        key: 11,
        ..Token::default()
    };
    let back = w.approve(&started, new);
    let new_key = w.come_back(&back, &started.cookie).await;
    assert_eq!(new_key.status(), StatusCode::SEE_OTHER);

    // A right answer under a status that says otherwise.
    w.pass(WINDOW);
    let started = w.start().await;
    let new = Token {
        key: 11,
        ..Token::default()
    };
    let back = w.approve(&started, new);
    *w.issuer.status.lock().unwrap() = 500;
    let failed = w.come_back(&back, &started.cookie).await;
    assert_eq!(failed.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_flood_of_starts_never_reaches_the_limit_of_the_issuer() {
    let w = World::new();
    let begin = || call(w.signin.routes(), Method::GET, SIGN_IN, Ask::default());
    let seen = || w.issuer.seen.lock().unwrap().len();
    // Failed attempts count too: the issuer may have counted them.
    *w.issuer.down.lock().unwrap() = true;
    for _ in 0..50 {
        assert_eq!(begin().await.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(seen(), 3);
    *w.issuer.down.lock().unwrap() = false;
    w.pass(WINDOW - 1);
    assert_eq!(begin().await.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(seen(), 3);
    w.pass(1);

    let first = w.start().await;
    for _ in 0..2 {
        w.start().await;
    }
    for _ in 0..50 {
        assert_eq!(begin().await.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(seen(), 6);
    // Nobody pushes out a sign-in that is under way.
    let back = w.approve(&first, Token::default());
    let done = w.come_back(&back, &first.cookie).await;
    assert_eq!(done.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn only_a_person_who_opens_the_address_starts_a_sign_in() {
    let w = World::new();
    let from = |site: &'static str, mode: &'static str, dest: &'static str| {
        [("site", site), ("mode", mode), ("dest", dest)]
            .into_iter()
            .fold(Ask::default(), |ask, (name, value)| {
                let name = format!("sec-fetch-{name}").parse().unwrap();
                ask.with(name, value)
            })
    };
    for (site, mode, dest) in [
        ("cross-site", "no-cors", "image"),
        ("cross-site", "navigate", "document"),
        ("cross-site", "navigate", "iframe"),
        ("same-site", "no-cors", "image"),
        ("same-site", "navigate", "iframe"),
        ("same-origin", "cors", "empty"),
    ] {
        let ask = from(site, mode, dest);
        let answer = call(w.signin.routes(), Method::GET, SIGN_IN, ask).await;
        assert_eq!(answer.status(), StatusCode::FORBIDDEN, "{site} {mode}");
    }
    assert_eq!(w.issuer.seen.lock().unwrap().len(), 0);
    // The page itself, a typed address, the launcher of the issuer, and a
    // browser that sends none of them. No refused start took a place.
    for site in ["same-origin", "none", "same-site"] {
        w.start_at(from(site, "navigate", "document")).await;
        w.pass(WINDOW);
    }
    let started = w.start().await;
    // The way back from the issuer stays open to every kind of navigation.
    let back = w.approve(&started, Token::default());
    let ask = from("cross-site", "navigate", "document")
        .with(header::COOKIE, format!("__Host-sign-in={}", started.cookie));
    let done = call(w.signin.routes(), Method::GET, &back, ask).await;
    assert!(cookie_of(&done, SESSION_COOKIE).is_some());
}

#[tokio::test]
async fn strangers_have_three_starts_and_leave_one_to_a_signed_in_browser() {
    let w = World::new();
    let token = w.sign_in().await;
    w.pass(WINDOW);
    let begin = |ask| call(w.signin.routes(), Method::GET, SIGN_IN, ask);
    let busy = StatusCode::SERVICE_UNAVAILABLE;
    for _ in 0..3 {
        w.start().await;
    }
    // A made-up session does not get the last one either.
    assert_eq!(begin(Ask::default()).await.status(), busy);
    let made_up = Ask::default().session(&"x".repeat(token.len()));
    assert_eq!(begin(made_up).await.status(), busy);
    w.start_at(Ask::default().session(&token)).await;
    // The issuer has five. Nobody gets more than four of them.
    for _ in 0..5 {
        assert_eq!(begin(Ask::default().session(&token)).await.status(), busy);
    }
}

#[tokio::test]
async fn a_session_ends_by_time_by_sign_out_and_by_configuration() {
    let mut w = World::new();
    let token = w.sign_in().await;
    w.pass(DAY - 1);
    assert_eq!(w.who(Ask::default().session(&token)), owner());
    w.pass(1);
    let refused = Err(Refusal::BadCredential);
    assert_eq!(w.who(Ask::default().session(&token)), refused);

    // The next sign-in clears away what has expired.
    let token = w.sign_in().await;
    assert_eq!(w.sessions(), 1);
    let end = |ask| call(w.signin.routes(), Method::POST, SIGN_OUT, ask);
    let foreign = end(Ask::default().session(&token).origin("https://other.test")).await;
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
    let without = end(Ask::default().session(&token)).await;
    assert_eq!(without.status(), StatusCode::FORBIDDEN);
    assert_eq!(w.who(Ask::default().session(&token)), owner());
    let done = end(Ask::default().session(&token).origin(ORIGIN)).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert_eq!(cookie_of(&done, SESSION_COOKIE).as_deref(), Some(""));
    assert_eq!(w.who(Ask::default().session(&token)), refused);
    assert_eq!(w.sessions(), 0);

    let token = w.sign_in().await;
    let changes: [fn(&mut Config); 2] = [
        |c| c.owner = "someone".into(),
        |c| c.session_seconds = DAY - 1,
    ];
    for change in changes {
        w.reopen(change);
        assert_eq!(w.who(Ask::default().session(&token)), refused);
    }
    w.reopen(|_| {});
    assert_eq!(w.who(Ask::default().session(&token)), owner());
    let elsewhere = "https://other.test/oauth2/v4";
    let mut file = exported();
    file["issuer"] = elsewhere.into();
    fs::write(w.dir.path().join("secret"), file.to_string()).unwrap();
    w.reopen(|c| c.issuer = elsewhere.into());
    assert_eq!(w.who(Ask::default().session(&token)), refused);
    fs::write(w.dir.path().join("secret"), exported().to_string()).unwrap();
    w.reopen(|_| {});

    // Another browser's sign-in leaves this one alone; one in the same browser
    // ends its earlier session.
    let second = w.sign_in().await;
    assert_eq!(w.who(Ask::default().session(&token)), owner());
    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    let ask = Ask::default()
        .session(&token)
        .with(header::COOKIE, format!("__Host-sign-in={}", started.cookie));
    call(w.signin.routes(), Method::GET, &back, ask).await;
    assert_eq!(w.who(Ask::default().session(&token)), refused);
    assert_eq!(w.who(Ask::default().session(&second)), owner());
}

#[tokio::test]
async fn a_cookie_of_another_name_never_decides() {
    let w = World::new();
    let token = w.sign_in().await;
    let who = |cookies: &[&[u8]]| {
        let mut headers = HeaderMap::new();
        for cookie in cookies {
            headers.append(header::COOKIE, HeaderValue::from_bytes(cookie).unwrap());
        }
        w.signin.identify(&Method::GET, &headers)
    };
    let own = format!("{SESSION_COOKIE}={token}").into_bytes();
    let with = |before: &[u8], after: &[u8]| [before, &own, after].concat();
    // A page of a neighbour name can set such a cookie for the whole domain.
    assert_eq!(who(&[&with("x=ü; ".as_bytes(), b"")]), owner());
    assert_eq!(who(&[&with(b"\xff\xfe; ", b" ; y=\xc3")]), owner());
    assert_eq!(who(&["x=ü".as_bytes(), &own]), owner());
    assert_eq!(who(&[&with(b"=; ;;a; ", b";")]), owner());
    // The own cookie is as strict as before.
    let bad = Err(Refusal::BadCredential);
    assert_eq!(who(&[&with(b"", "ü".as_bytes())]), bad);
    assert_eq!(who(&[&with(b"", b"\xff")]), bad);
    assert_eq!(who(&[&own, &own]), bad);
    assert_eq!(who(&[&with(&with(b"", b"; "), b"")]), bad);
    let none = Err(Refusal::NoCredential);
    assert_eq!(who(&[&with(b"x", b"")]), none);
    assert_eq!(who(&["x=ü".as_bytes()]), none);
}

#[tokio::test]
async fn a_changing_request_of_a_browser_must_come_from_the_own_page() {
    let w = World::new();
    let token = w.sign_in().await;
    let bearer = w.signin.credentials().issue("s1").unwrap();
    let person = || Ask::default().session(&token);
    let program = || Ask::default().bearer(bearer.expose());
    let ask = |method: Method, ask: Ask| w.signin.identify(&method, &ask.headers());
    let wrong = Err(Refusal::WrongOrigin);

    assert_eq!(ask(Method::GET, person()), owner());
    assert_eq!(ask(Method::POST, person().origin(ORIGIN)), owner());
    for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
        assert_eq!(ask(method, person()), wrong);
    }
    let socket = person().with(header::UPGRADE, "websocket");
    assert_eq!(ask(Method::GET, socket), wrong);
    for origin in [
        "null",
        "https://other.test",
        "http://service.test",
        "https://service.test.other",
    ] {
        assert_eq!(ask(Method::POST, person().origin(origin)), wrong);
        assert_eq!(ask(Method::GET, person().origin(origin)), wrong);
        assert_eq!(ask(Method::POST, program().origin(origin)), wrong);
    }
    let twice = person().origin(ORIGIN).origin("https://other.test");
    assert_eq!(ask(Method::POST, twice), wrong);
    // A program sends its credential on purpose and has no origin.
    assert_eq!(ask(Method::POST, program()), agent("s1"));
}

#[tokio::test]
async fn a_program_has_its_own_revocable_credential_and_is_never_a_person() {
    let mut w = World::new();
    let person = w.sign_in().await;
    let credentials = w.signin.credentials();
    let first = credentials.issue("s1").unwrap();
    let other = credentials.issue("host.a:1").unwrap();
    let bearer = |token: &str| w.who(Ask::default().bearer(token));
    let refused = Err(Refusal::BadCredential);
    assert_eq!(bearer(first.expose()), agent("s1"));
    assert_eq!(bearer(other.expose()), agent("host.a:1"));

    // Neither kind works in the place of the other, nor both together.
    assert_eq!(bearer(&person), refused);
    assert_eq!(w.who(Ask::default().session(first.expose())), refused);
    let both = Ask::default().session(&person).bearer(first.expose());
    assert_eq!(w.who(both), refused);
    let two = Ask::default().bearer(first.expose()).bearer(other.expose());
    assert_eq!(w.who(two), refused);
    let two = Ask::default().session(&person).session(&person);
    assert_eq!(w.who(two), refused);

    let secret = other.expose().rsplit_once('.').unwrap().1;
    let stolen = format!("s1.{secret}");
    for bad in [stolen.as_str(), "s1.", "s1", "", ".x", "../agents/s1.x"] {
        assert_eq!(bearer(bad), refused, "{bad}");
    }
    let basic = Ask::default().with(header::AUTHORIZATION, first.expose());
    assert_eq!(w.who(basic), refused);
    assert_eq!(w.who(Ask::default()), Err(Refusal::NoCredential));
    for bad in ["", ".s", "../x", "a/b", &"a".repeat(129)] {
        assert!(credentials.issue(bad).is_err(), "{bad}");
    }

    // On disk: digests only, for the owner of the process only.
    for dir in ["agents", "persons"] {
        for file in fs::read_dir(w.dir.path().join("state").join(dir)).unwrap() {
            let path = file.unwrap().path();
            let all = format!("{}{}", path.display(), fs::read_to_string(&path).unwrap());
            for token in [&person, first.expose(), other.expose(), secret] {
                assert!(!all.contains(token));
            }
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
    assert_eq!(format!("{first:?}"), "Secret(..)");

    // One per name: a new one replaces the old one.
    let second = credentials.issue("s1").unwrap();
    assert_eq!(bearer(first.expose()), refused);
    assert_eq!(bearer(second.expose()), agent("s1"));
    // An administration command beside the service revokes at once.
    let beside = Credentials::open(&w.dir.path().join("state")).unwrap();
    assert!(beside.revoke("s1").unwrap());
    assert!(!beside.revoke("s1").unwrap());
    assert_eq!(bearer(second.expose()), refused);
    w.reopen(|_| {});
    assert_eq!(w.who(Ask::default().bearer(second.expose())), refused);
    let kept = Ask::default().bearer(other.expose());
    assert_eq!(w.who(kept), agent("host.a:1"));
}

#[tokio::test]
async fn nothing_behind_the_guard_runs_without_a_verified_asker() {
    let w = World::new();
    let ran = Arc::new(AtomicU64::new(0));
    let count = ran.clone();
    let api = Router::new().route(
        "/v1/commands",
        any(move |Extension(who): Extension<Who>| {
            count.fetch_add(1, Ordering::SeqCst);
            async move { format!("{who:?}") }
        }),
    );
    let app = w.signin.protect(api, |who| who).merge(w.signin.routes());
    let go = |ask| call(app.clone(), Method::POST, "/v1/commands", ask);
    let none = go(Ask::default()).await;
    assert_eq!(none.status(), StatusCode::UNAUTHORIZED);
    let body = axum::body::to_bytes(none.into_body(), 1024).await.unwrap();
    let body: HashMap<String, String> = serde_json::from_slice(&body).unwrap();
    assert_eq!((body.len(), body["tag"].as_str()), (4, "error"));
    let bad = go(Ask::default().bearer("s1.x")).await;
    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);
    let token = w.sign_in().await;
    let foreign = go(Ask::default().session(&token)).await;
    assert_eq!(foreign.status(), StatusCode::FORBIDDEN);
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    let good = go(Ask::default().session(&token).origin(ORIGIN)).await;
    let body = axum::body::to_bytes(good.into_body(), 1024).await.unwrap();
    assert!(String::from_utf8_lossy(&body).contains(OWNER));
}

#[tokio::test]
async fn a_store_that_cannot_be_read_signs_nobody_in() {
    let w = World::new();
    let token = w.sign_in().await;
    let state = w.dir.path().join("state");
    let record = fs::read_dir(state.join("persons")).unwrap().next();
    fs::write(record.unwrap().unwrap().path(), "{}").unwrap();
    let asked = w.who(Ask::default().session(&token));
    assert!(matches!(asked, Err(Refusal::Unavailable(_))));
    fs::create_dir(state.join("agents/s1")).unwrap();
    let asked = w.who(Ask::default().bearer("s1.x"));
    assert!(matches!(asked, Err(Refusal::Unavailable(_))));
}

#[test]
fn a_doubtful_configuration_does_not_start() {
    let w = World::new();
    let changes: [fn(&mut Config); 11] = [
        |c| c.public_origin = "http://service.test".into(),
        |c| c.public_origin = "https://service.test/".into(),
        |c| c.public_origin = "https://service.test/a".into(),
        |c| c.public_origin = "https://Service.test".into(),
        |c| c.client_id = "AgICAgICAgICAgICAgICAg".into(),
        |c| c.owner = " ".into(),
        |c| c.owner = "a".repeat(513),
        |c| c.session_seconds = 59,
        |c| c.session_seconds = 30 * DAY + 1,
        |c| c.client_secret_file.push("absent"),
        |c| c.client_secret_file = "/".into(),
    ];
    for (n, change) in changes.into_iter().enumerate() {
        let mut config = config(&w.dir);
        change(&mut config);
        assert!(open(&w.issuer, config).is_err(), "change {n}");
    }
    let secret = w.dir.path().join("secret");
    for (bits, good) in [(0o400, true), (0o440, true), (0o604, false), (0o620, false)] {
        mode(&secret, bits);
        assert_eq!(open(&w.issuer, config(&w.dir)).is_ok(), good, "{bits:o}");
    }
    mode(&secret, 0o600);
    let hex = exported()["private_key_hex"].as_str().unwrap().to_owned();
    for (field, value) in [
        ("issuer", "https://other.test/oauth2/v4".to_owned()),
        ("principal_id", "AgICAgICAgICAgICAgICAg".to_owned()),
        ("key_alg", "ed25519".to_owned()),
        ("key_id", CLIENT.to_owned()),
        ("private_key_hex", hex[2..].to_owned()),
        ("private_key_hex", format!("{hex}00")),
        ("private_key_hex", format!("00{}", &hex[2..])),
        ("private_key_hex", format!("zz{}", &hex[2..])),
    ] {
        let mut file = exported();
        file[field] = value.into();
        fs::write(&secret, file.to_string()).unwrap();
        let error = open(&w.issuer, config(&w.dir)).err().unwrap().to_string();
        assert!(error.starts_with("client_secret_file: "), "{field}");
        assert!(!error.contains(&hex[2..10]));
    }
    // Consistent, but not what an issuer could mean.
    for (field, value) in [
        ("issuer", "http://issuer.test/oauth2/v4"),
        ("issuer", "https://issuer.test"),
        ("issuer", "https://issuer.test/oauth2/v4/"),
        ("issuer", "https://issuer.test/a/oauth2/v4"),
        ("principal_id", "client"),
    ] {
        let mut file = exported();
        file[field] = value.into();
        fs::write(&secret, file.to_string()).unwrap();
        let mut config = config(&w.dir);
        match field {
            "issuer" => config.issuer = value.into(),
            _ => config.client_id = value.into(),
        }
        assert!(open(&w.issuer, config).is_err(), "{value}");
    }
    fs::write(&secret, exported().to_string()).unwrap();
    assert!(open(&w.issuer, config(&w.dir)).is_ok());
    mode(&w.dir.path().join("state"), 0o770);
    assert!(open(&w.issuer, config(&w.dir)).is_err());

    let text = r#"{"issuer":"a","client_id":"b","account_epoch":1,"key_generation":1,"capability_generation":1,"client_secret_file":"c","public_origin":"d","owner":"e","session_seconds":60,"state_dir":"f"}"#;
    assert!(serde_json::from_str::<Config>(text).is_ok());
    assert!(serde_json::from_str::<Config>(&text.replace("}", ",\"x\":1}")).is_err());
    assert!(serde_json::from_str::<Config>(&text.replace("\"owner\":\"e\",", "")).is_err());
}

#[tokio::test]
async fn the_way_out_takes_no_redirect_no_large_answer_and_no_plain_text() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicU64::new(0));
    let count = hits.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            count.fetch_add(1, Ordering::SeqCst);
            let mut buffer = [0; 2048];
            let n = stream.read(&mut buffer).unwrap();
            let head = String::from_utf8_lossy(&buffer[..n]).into_owned();
            let size = if head.starts_with("GET /large") {
                64 * 1024 + 1
            } else {
                64 * 1024
            };
            let status = if head.starts_with("GET /moved") {
                "302 Found\r\nLocation: /other"
            } else {
                "200 OK"
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {size}\r\n\r\n{}",
                "a".repeat(size)
            );
        }
    });
    let get = |path: &str| {
        axum::http::Request::builder()
            .uri(format!("{base}{path}"))
            .body(Vec::new())
            .unwrap()
    };
    let plain = https(false).unwrap();
    let full = plain(get("/full")).await.unwrap();
    assert_eq!(full.body().len(), 64 * 1024);
    assert!(plain(get("/large")).await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    let moved = plain(get("/moved")).await.unwrap();
    assert_eq!(moved.status(), StatusCode::FOUND);
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert!(https(true).unwrap()(get("/full")).await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert!(oidc::unix_now() > 1_700_000_000);
}

#[tokio::test]
async fn r10_browser_session() {
    let mut w = World::new();
    w.reopen(|c| c.session_seconds = 43_200);
    let first = w.sign_in().await;
    let done = call(
        w.signin.routes(),
        Method::POST,
        SIGN_OUT,
        Ask::default().session(&first).origin(ORIGIN),
    )
    .await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        call(
            w.signin.routes(),
            Method::GET,
            "/v1/me",
            Ask::default().session(&first)
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    let me = |ask| call(w.signin.routes(), Method::GET, "/v1/me", ask);
    let agent = w.signin.credentials().issue("test").unwrap();
    for ask in [Ask::default(), Ask::default().bearer(agent.expose())] {
        assert_eq!(me(ask).await.status(), StatusCode::UNAUTHORIZED);
    }
    let token = w.sign_in().await;
    let expires = (w.issuer.now() + 43_200) * 1000;
    w.pass(43_199);
    let response = me(Ask::default().session(&token)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let body = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"person":OWNER,"expires_ms":expires})
    );
    w.pass(1);
    assert_eq!(
        me(Ask::default().session(&token)).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn r10_origin_bound_sign_in() {
    let mut w = World::new();
    let other = "https://second.test:8443";
    w.signin = w.signin.with_origins(vec![other.into()]).unwrap();
    for ask in [
        Ask::default(),
        Ask::default().with(header::HOST, "third.test"),
        Ask::default()
            .with(header::HOST, "service.test")
            .with(header::HOST, "second.test:8443"),
    ] {
        assert!(!w.signin.accepts_host(&ask.headers()));
    }
    assert!(
        w.signin.accepts_host(
            &Ask::default()
                .with(header::HOST, "second.test:8443")
                .headers()
        )
    );
    w.issuer
        .principal
        .lock()
        .unwrap()
        .callbacks
        .push(format!("{other}{CALLBACK}"));
    let at = |origin: &str| Ask::default().with(header::HOST, &origin[8..]);
    for (here, there) in [(other, ORIGIN), (ORIGIN, other)] {
        let start = w.start_at(at(here)).await;
        assert_eq!(
            w.issuer.pushed.lock().unwrap()[&start.request].0["redirect_uri"],
            format!("{here}{CALLBACK}")
        );
        let back = w.approve(&start, Token::default());
        let finish = |origin| {
            call(
                w.signin.routes(),
                Method::GET,
                &back,
                at(origin).with(header::COOKIE, format!("__Host-sign-in={}", start.cookie)),
            )
        };
        let before = w.token_requests();
        assert_eq!(finish(there).await.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(w.token_requests(), before);
        let response = finish(here).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        let token = cookie_of(&response, SESSION_COOKIE).unwrap();
        let who = |host, origin| {
            w.signin.identify(
                &Method::POST,
                &at(host).session(&token).origin(origin).headers(),
            )
        };
        assert_eq!(who(here, here), owner());
        let info = call(
            w.signin.routes(),
            Method::GET,
            "/v1/me",
            at(here).session(&token),
        )
        .await;
        assert_eq!(info.status(), StatusCode::OK);
        assert_eq!(who(here, there), Err(Refusal::WrongOrigin));
        assert!(who(there, there).is_err());
        let end = call(
            w.signin.routes(),
            Method::POST,
            SIGN_OUT,
            at(here).session(&token).origin(here),
        )
        .await;
        assert_eq!(end.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            call(
                w.signin.routes(),
                Method::GET,
                "/v1/me",
                at(here).session(&token)
            )
            .await
            .status(),
            StatusCode::UNAUTHORIZED
        );
    }
}

fn primary_host() -> Ask {
    Ask::default().with(header::HOST, &ORIGIN["https://".len()..])
}

#[tokio::test]
async fn dd1_me_rejects_the_other_configured_origin() {
    let mut w = World::new();
    let token = w.sign_in().await;
    let other = "https://second.test";
    w.signin = w.signin.with_origins(vec![other.into()]).unwrap();
    for (origin, expected) in [(other, StatusCode::FORBIDDEN), (ORIGIN, StatusCode::OK)] {
        let ask = primary_host().session(&token).origin(origin);
        let response = call(w.signin.routes(), Method::GET, "/v1/me", ask).await;
        assert_eq!(response.status(), expected);
    }
}

#[tokio::test]
async fn dd1_sign_in_rejects_the_other_configured_origin_before_contacting_issuer() {
    let mut w = World::new();
    let other = "https://second.test";
    w.signin = w.signin.with_origins(vec![other.into()]).unwrap();
    let ask = primary_host().origin(other);
    let response = call(w.signin.routes(), Method::GET, SIGN_IN, ask).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(w.issuer.pushed.lock().unwrap().is_empty());
    w.start_at(primary_host().origin(ORIGIN)).await;
}

#[tokio::test]
async fn dd1_me_rejects_bearer_alongside_valid_browser_cookie() {
    let w = World::new();
    let token = w.sign_in().await;
    let agent = w.signin.credentials().issue("test").unwrap();
    let me = |ask| call(w.signin.routes(), Method::GET, "/v1/me", ask);
    let both = primary_host().session(&token).bearer(agent.expose());
    assert_eq!(me(both).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        me(primary_host().session(&token)).await.status(),
        StatusCode::OK
    );
}

#[test]
fn dd1_single_origin_outer_guard_requires_host() {
    let w = World::new();
    assert!(w.signin.accepts_host(&primary_host().headers()));
    assert!(
        !w.signin
            .accepts_host(&Ask::default().origin(ORIGIN).headers())
    );
}

mod revocation;

#[tokio::test]
async fn all_browsers_requires_recent_approval_and_ends_other_browsers_first() {
    let w = World::new();
    let old = w.sign_in().await;
    w.pass(301);
    let current = w.sign_in().await;
    let end = |ask| {
        call(
            w.signin.all_browsers(|| true),
            Method::POST,
            "/auth/sign-out-all",
            ask,
        )
    };
    let ask = |token: &str| Ask::default().session(token).origin(ORIGIN);
    assert_eq!(
        end(ask(&old)).await.status(),
        StatusCode::PRECONDITION_REQUIRED
    );
    assert_eq!(
        end(Ask::default().session(&current)).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(w.sessions(), 2);
    let failed = call(
        w.signin.all_browsers(|| false),
        Method::POST,
        "/auth/sign-out-all",
        ask(&current),
    )
    .await;
    assert_eq!(failed.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(w.who(ask(&current)), owner());
    assert_eq!(end(ask(&current)).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(w.sessions(), 0);
    assert_eq!(w.who(ask(&old)), Err(Refusal::BadCredential));
    w.pass(1); // Cardea approval must be strictly later than the cutoff.
    let later = w.sign_in().await;
    assert_ne!(end(ask(&current)).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(w.who(ask(&later)), owner());
}

#[tokio::test]
async fn a_browser_cannot_register_while_all_sessions_are_ending() {
    let w = World::new();
    let token = w.sign_in().await;
    let auth = w.signin.clone();
    let api = w
        .signin
        .all_browsers(move || auth.browser_registration().is_err());
    let ask = Ask::default().session(&token).origin(ORIGIN);
    let response = call(api, Method::POST, "/auth/sign-out-all", ask).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(response.headers()["x-matrix-revoked"], "1");
    assert!(w.signin.browser_registration().is_ok());
    assert_eq!(
        w.who(Ask::default().session(&token)),
        Err(Refusal::BadCredential)
    );
}

#[tokio::test]
async fn browser_inventory_is_private_scoped_and_expires() {
    let w = World::new();
    let old = w.sign_in().await;
    w.pass(DAY);
    let first = w.sign_in().await;
    let other = w.sign_in().await;
    let current = Ask::default().session(&first);
    let api = w.signin.browser_inventory();
    let read = |ask| call(api.clone(), Method::GET, "/v1/settings/security", ask);
    let agent = w.signin.credentials().issue("agent").unwrap();
    for ask in [
        Ask::default().bearer(agent.expose()),
        Ask::default().session(&old),
        Ask::default()
            .session(&first)
            .origin("https://foreign.test"),
    ] {
        assert_eq!(read(ask).await.status(), StatusCode::FORBIDDEN);
    }
    let path = w.dir.path().join("state/persons");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(path.join(store::digest(&first))).unwrap()).unwrap();
    for (field, key) in [("subject", "foreign-owner"), ("issuer", "foreign-issuer")] {
        let mut foreign = record.clone();
        foreign[field] = key.into();
        fs::write(path.join(store::digest(key)), foreign.to_string()).unwrap();
    }
    fs::write(
        path.join(store::browser_key("https://removed.test", "old")),
        record.to_string(),
    )
    .unwrap();
    let response = read(current).await;
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = axum::body::to_bytes(response.into_body(), 2048)
        .await
        .unwrap();
    let expires = record["expires"].as_u64().unwrap() * 1000;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        serde_json::json!({
            "sessions":[{"current":true,"expires_ms":expires},{"current":false,"expires_ms":expires}]
        })
    );
    let end = Ask::default().session(&other).origin(ORIGIN);
    assert_eq!(
        call(w.signin.routes(), Method::POST, SIGN_OUT, end)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    let response = read(Ask::default().session(&first)).await;
    let bytes = axum::body::to_bytes(response.into_body(), 2048)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["sessions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn only_the_recent_browser_can_widen_an_edit() {
    let w = World::new();
    let old = w.sign_in().await;
    w.pass(300);
    let current = w.sign_in().await;
    let Who::Person { subject } = owner().unwrap() else {
        panic!()
    };
    let headers = |token: &str| Ask::default().session(token).origin(ORIGIN).headers();
    let check = |token: &str, name: &str| {
        w.signin
            .browser_edit(&headers(token), name, |recent| recent())
    };
    assert_eq!(check(&old, &subject), Ok(false));
    assert_eq!(check(&current, &subject), Ok(true));
    assert_eq!(check(&current, "other"), Err(StatusCode::FORBIDDEN));
    w.signin
        .browser_edit(&headers(&current), &subject, |recent| {
            w.pass(299);
            assert!(recent());
            w.pass(1);
            assert!(!recent());
        })
        .unwrap();
}

#[tokio::test]
async fn extension_proof_is_the_same_recent_browser_as_global_logout() {
    let w = World::new();
    let cookie = w.sign_in().await;
    let ask = || Ask::default().session(&cookie).origin(ORIGIN).headers();
    assert_eq!(w.signin.recent_browser(&ask()), Ok(w.issuer.now() + 300));
    assert_eq!(
        w.signin
            .recent_browser(&Ask::default().session(&cookie).headers()),
        Err(StatusCode::FORBIDDEN)
    );
    w.pass(300);
    assert_eq!(
        w.signin.recent_browser(&ask()),
        Err(StatusCode::PRECONDITION_REQUIRED)
    );
}

#[tokio::test]
async fn selected_profile_only_and_sessions_are_bound_to_its_issuer() {
    use cardea_core::{installation::STANDARD_ISSUER, kernel_v4::machine};
    use serde_json::{Value, json};

    let w = World::new();
    let v4 = w.sign_in().await;
    let seed = [17; 32];
    let path = w.dir.path().join("v1");
    fs::write(&path, URL_SAFE_NO_PAD.encode(seed)).unwrap();
    mode(&path, 0o600);
    let mut settings = json!({
        "public_origin": ORIGIN, "owner": OWNER, "session_seconds": DAY,
        "state_dir": w.dir.path().join("state"),
        "issuer": ISSUER, "client_id": CLIENT, "client_secret_file": w.dir.path().join("secret"),
        "account_epoch": 5, "key_generation": 3, "capability_generation": 2,
        "v1_seed_file": path, "v1_profile": {
            "issuer": STANDARD_ISSUER, "principal_id": CLIENT, "subject": OWNER,
            "kid": machine::SigningKey::from_seed(&seed).public_key().key_id(),
            "callback_uri": format!("{ORIGIN}{CALLBACK}")
        }
    });
    let load = |raw: &Value| {
        let cfg = serde_json::from_value(raw.clone()).ok()?;
        open(&w.issuer, cfg).ok()
    };
    let accepts = |auth: &SignIn, token: &str| {
        auth.identify(&Method::GET, &Ask::default().session(token).headers())
            .is_ok()
    };
    let old = load(&settings).unwrap();
    assert!(accepts(&old, &v4));
    for bad in [json!("auto"), Value::Null, json!(1)] {
        settings["protocol"] = bad;
        assert!(load(&settings).is_none());
    }
    settings["protocol"] = json!("v1");
    let new = load(&settings).unwrap();
    assert!(!accepts(&new, &v4));
    let v1 = store::Persons::open(&w.dir.path().join("state"))
        .unwrap()
        .create(
            "",
            &store::Person {
                issuer: STANDARD_ISSUER.into(),
                subject: OWNER.into(),
                expires: w.issuer.now() + 60,
            },
        )
        .unwrap();
    assert!(accepts(&new, v1.expose()));
    assert!(!accepts(&old, v1.expose()));
    for field in [
        "issuer",
        "principal_id",
        "kid",
        "callback_uri",
        "subject",
        "extra",
    ] {
        let mut bad = settings.clone();
        bad["v1_profile"][field] = json!("wrong");
        assert!(load(&bad).is_none(), "{field}");
    }
    let mut single = settings.clone();
    single["issuer"] = json!(false);
    single.as_object_mut().unwrap().remove("client_secret_file");
    assert!(load(&single).is_some());
    for bad in [
        URL_SAFE_NO_PAD.encode([3; 32]),
        format!("{}=", URL_SAFE_NO_PAD.encode(seed)),
        URL_SAFE_NO_PAD.encode([17; 31]),
    ] {
        fs::write(&path, bad).unwrap();
        assert!(load(&settings).is_none());
    }
    settings["protocol"] = json!("v4");
    settings["v1_profile"] = json!(false);
    assert!(accepts(&load(&settings).unwrap(), &v4));
}

#[test]
fn sign_in_settings_reject_positional_arrays() {
    let positional = serde_json::json!([
        ORIGIN, OWNER, DAY, "/state", "v4", ISSUER, CLIENT, 5, 3, 2, "/secret", null, null
    ]);
    assert!(serde_json::from_value::<Config>(positional).is_err());
}

fn set(response: &Response) -> Vec<&str> {
    let all = response.headers().get_all(header::SET_COOKIE).iter();
    all.map(|v| v.to_str().unwrap()).collect()
}

#[tokio::test]
async fn a_place_gets_the_same_session_and_never_outlives_it() {
    let w = World::new();
    let token = w.sign_in().await;
    w.pass(100);
    let enter = |ask| call(w.signin.place_routes(), Method::POST, PLACE, ask);
    let done = enter(Ask::default().session(&token).origin(ORIGIN)).await;
    assert_eq!(done.status(), StatusCode::NO_CONTENT);
    assert_eq!(done.headers()[header::CACHE_CONTROL], "no-store");
    let left = DAY - 100;
    assert_eq!(
        set(&done),
        [format!(
            "__Secure-place={token}; Domain=service.test; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={left}"
        )]
    );
    // One session, not a second one in the list of browsers.
    assert_eq!(w.sessions(), 1);

    for (ask, status) in [
        (Ask::default().origin(ORIGIN), StatusCode::UNAUTHORIZED),
        (
            Ask::default().session("unknown").origin(ORIGIN),
            StatusCode::UNAUTHORIZED,
        ),
        (Ask::default().session(&token), StatusCode::FORBIDDEN),
        (
            Ask::default()
                .session(&token)
                .origin("https://gz.service.test"),
            StatusCode::FORBIDDEN,
        ),
        // The cookie of the place is no way in by itself.
        (
            Ask::default()
                .with(header::COOKIE, format!("__Secure-place={token}"))
                .origin(ORIGIN),
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        let refused = enter(ask).await;
        assert_eq!(refused.status(), status);
        assert!(set(&refused).is_empty());
    }
    w.pass(DAY);
    let late = enter(Ask::default().session(&token).origin(ORIGIN)).await;
    assert_eq!(late.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_sign_out_ends_the_place_too() {
    let w = World::new();
    // The browser signed in again since it last used the place.
    let (older, token) = (w.sign_in().await, w.sign_in().await);
    let both = |ask: Ask| {
        ask.session(&token)
            .with(header::COOKIE, format!("__Secure-place={older}"))
            .origin(ORIGIN)
    };
    let out = call(
        w.signin.routes(),
        Method::POST,
        SIGN_OUT,
        both(Ask::default()),
    )
    .await;
    assert_eq!(out.status(), StatusCode::NO_CONTENT);
    assert_eq!(w.sessions(), 0);
    assert_eq!(set(&out).len(), 2);
    assert_eq!(
        set(&out)[1],
        "__Secure-place=; Domain=service.test; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0"
    );

    // A browser that never used one gets the answer it always got.
    w.pass(WINDOW);
    let token = w.sign_in().await;
    let ask = Ask::default().session(&token).origin(ORIGIN);
    let plain = call(w.signin.routes(), Method::POST, SIGN_OUT, ask).await;
    assert_eq!(set(&plain).len(), 1);

    let token = w.sign_in().await;
    w.signin.0.record_test_approval(&token);
    let ask = Ask::default()
        .session(&token)
        .with(header::COOKIE, format!("__Secure-place={token}"))
        .origin(ORIGIN);
    let all = call(
        w.signin.all_browsers(|| true),
        Method::POST,
        "/auth/sign-out-all",
        ask,
    )
    .await;
    assert_eq!(all.status(), StatusCode::NO_CONTENT);
    assert!(set(&all)[1].starts_with("__Secure-place=; "));
}
