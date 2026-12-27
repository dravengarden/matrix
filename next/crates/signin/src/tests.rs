use super::*;
use crate::oidc::{Fetch, https, unix_now};
use axum::{Extension, body::Body, routing::any};
use openidconnect::{
    AsyncHttpClient, Audience, ClientId, EmptyAdditionalClaims, HttpRequest, HttpResponse,
    IssuerUrl, JsonWebKeyId, Nonce, PkceCodeChallenge, PkceCodeVerifier, PrivateSigningKey,
    StandardClaims, SubjectIdentifier,
    core::{
        CoreHmacKey, CoreIdToken, CoreIdTokenClaims, CoreJsonWebKeySet, CoreJwsSigningAlgorithm,
        CoreRsaPrivateSigningKey,
    },
};
use rsa::pkcs1::{EncodeRsaPrivateKey, LineEnding};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tower::ServiceExt;

const ISSUER: &str = "https://issuer.test/oidc";
const ORIGIN: &str = "https://service.test";
const OWNER: &str = "owner-1";
const SECRET: &str = "client secret/1";
const DAY: u64 = 24 * 3600;

// Small keys, made for each run: they only have to be different.
static PEMS: LazyLock<[String; 2]> = LazyLock::new(|| {
    [(); 2].map(|()| {
        rsa::RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 1024)
            .unwrap()
            .to_pkcs1_pem(LineEnding::LF)
            .unwrap()
            .to_string()
    })
});

fn key(n: usize) -> CoreRsaPrivateSigningKey {
    CoreRsaPrivateSigningKey::from_pem(&PEMS[n], Some(JsonWebKeyId::new("k".into()))).unwrap()
}

/// What the issuer will put into the next ID token.
#[derive(Clone)]
struct Token {
    issuer: &'static str,
    audience: Vec<&'static str>,
    party: Option<&'static str>,
    subject: &'static str,
    nonce: Option<String>,
    issued: i64,
    expires: i64,
    key: usize,
    symmetric: bool,
    absent: bool,
}

impl Default for Token {
    fn default() -> Self {
        Self {
            issuer: ISSUER,
            audience: vec!["client"],
            party: None,
            subject: OWNER,
            nonce: None,
            issued: 0,
            expires: 300,
            key: 0,
            symmetric: false,
            absent: false,
        }
    }
}

struct Issuer {
    now: AtomicU64,
    down: Mutex<bool>,
    name: Mutex<&'static str>,
    authorize: Mutex<&'static str>,
    published: Mutex<usize>,
    /// Code to PKCE challenge, nonce and token.
    codes: Mutex<HashMap<String, (String, String, Token)>>,
    seen: Mutex<Vec<String>>,
}

impl Issuer {
    fn now(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    fn answer(&self, request: &HttpRequest) -> io::Result<HttpResponse> {
        let uri = request.uri().to_string();
        self.seen.lock().unwrap().push(uri.clone());
        if *self.down.lock().unwrap() {
            return Err(io::Error::other("down"));
        }
        let body = match uri.strip_prefix(ISSUER).unwrap() {
            "/.well-known/openid-configuration" => serde_json::json!({
                "issuer": *self.name.lock().unwrap(),
                "authorization_endpoint": *self.authorize.lock().unwrap(),
                "token_endpoint": format!("{ISSUER}/token"),
                "jwks_uri": format!("{ISSUER}/jwks"),
                "response_types_supported": ["code"],
                "subject_types_supported": ["public"],
                "id_token_signing_alg_values_supported": ["RS256"],
            })
            .to_string(),
            "/jwks" => {
                let key = key(*self.published.lock().unwrap());
                serde_json::to_string(&CoreJsonWebKeySet::new(vec![key.as_verification_key()]))
                    .unwrap()
            }
            "/token" => match self.token(request) {
                Some(body) => body,
                None => {
                    let mut refused = HttpResponse::new(br#"{"error":"invalid_grant"}"#.to_vec());
                    *refused.status_mut() = StatusCode::BAD_REQUEST;
                    return Ok(refused);
                }
            },
            other => panic!("unexpected {other}"),
        };
        let mut response = HttpResponse::new(body.into_bytes());
        let json = HeaderValue::from_static("application/json");
        response.headers_mut().insert(header::CONTENT_TYPE, json);
        Ok(response)
    }

    fn token(&self, request: &HttpRequest) -> Option<String> {
        // "client:client+secret%2F1", form-encoded before Basic.
        let basic = "Basic Y2xpZW50OmNsaWVudCtzZWNyZXQlMkYx";
        assert_eq!(request.headers()[header::AUTHORIZATION], basic);
        let form: HashMap<_, _> = url::form_urlencoded::parse(request.body())
            .into_owned()
            .collect();
        assert_eq!(form["redirect_uri"], format!("{ORIGIN}{CALLBACK}"));
        let (challenge, nonce, token) = self.codes.lock().unwrap().remove(&form["code"])?;
        let verifier = PkceCodeVerifier::new(form["code_verifier"].clone());
        assert_eq!(
            PkceCodeChallenge::from_code_verifier_sha256(&verifier).as_str(),
            challenge
        );
        let mut body = serde_json::json!({"access_token": "unused", "token_type": "Bearer"});
        if !token.absent {
            body["id_token"] = serde_json::to_value(self.sign(token, nonce)).unwrap();
        }
        Some(body.to_string())
    }

    fn sign(&self, token: Token, nonce: String) -> CoreIdToken {
        let at = |delta: i64| {
            chrono::DateTime::from_timestamp(i64::try_from(self.now()).unwrap() + delta, 0).unwrap()
        };
        let claims = CoreIdTokenClaims::new(
            IssuerUrl::new(token.issuer.into()).unwrap(),
            token
                .audience
                .iter()
                .map(|a| Audience::new((*a).into()))
                .collect(),
            at(token.expires),
            at(token.issued),
            StandardClaims::new(SubjectIdentifier::new(token.subject.into())),
            EmptyAdditionalClaims {},
        )
        .set_nonce(Some(Nonce::new(token.nonce.unwrap_or(nonce))))
        .set_authorized_party(token.party.map(|p| ClientId::new(p.into())));
        if token.symmetric {
            let key = CoreHmacKey::new(SECRET.as_bytes());
            let alg = CoreJwsSigningAlgorithm::HmacSha256;
            CoreIdToken::new(claims, &key, alg, None, None).unwrap()
        } else {
            let alg = CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256;
            CoreIdToken::new(claims, &key(token.key), alg, None, None).unwrap()
        }
    }
}

struct World {
    issuer: Arc<Issuer>,
    dir: tempfile::TempDir,
    signin: SignIn,
}

fn open(issuer: &Arc<Issuer>, config: Config) -> Result<SignIn, Error> {
    let (network, clock) = (issuer.clone(), issuer.clone());
    let fetch = Fetch(Box::new(move |request| {
        let answer = network.answer(&request);
        Box::pin(async move { answer })
    }));
    SignIn::with(config, fetch, Arc::new(move || clock.now()))
}

fn config(dir: &tempfile::TempDir) -> Config {
    Config {
        issuer: ISSUER.into(),
        client_id: "client".into(),
        client_secret_file: dir.path().join("secret"),
        public_origin: ORIGIN.into(),
        owner: OWNER.into(),
        session_seconds: DAY,
        state_dir: dir.path().join("state"),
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
    query: HashMap<String, String>,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("secret"), format!("{SECRET}\n")).unwrap();
        mode(&dir.path().join("secret"), 0o600);
        let issuer = Arc::new(Issuer {
            now: AtomicU64::new(1_800_000_000),
            down: Mutex::new(false),
            name: Mutex::new(ISSUER),
            authorize: Mutex::new("https://issuer.test/oidc/authorize"),
            published: Mutex::new(0),
            codes: Mutex::default(),
            seen: Mutex::default(),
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
        let response = call(self.signin.routes(), Method::GET, SIGN_IN, Ask::default()).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        let to = url::Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
        Started {
            cookie: cookie_of(&response, "__Host-sign-in").unwrap(),
            query: to.query_pairs().into_owned().collect(),
        }
    }

    /// The owner approves; the browser is sent back with this address.
    fn approve(&self, started: &Started, token: Token) -> String {
        let code = format!("code-{}", self.issuer.codes.lock().unwrap().len());
        let q = &started.query;
        let kept = (q["code_challenge"].clone(), q["nonce"].clone(), token);
        self.issuer.codes.lock().unwrap().insert(code.clone(), kept);
        callback(&[("code", &code), ("state", &q["state"]), ("iss", ISSUER)])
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
        fs::read_dir(dir).unwrap().count()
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
    let q = &started.query;
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], "client");
    assert_eq!(q["scope"], "openid");
    assert_eq!(q["redirect_uri"], format!("{ORIGIN}{CALLBACK}"));
    assert_eq!(q["code_challenge_method"], "S256");
    assert!(q["state"].len() >= 22 && q["nonce"].len() >= 22);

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
    let other = w.start().await;
    for case in 0..8 {
        let started = w.start().await;
        let good = w.approve(&started, Token::default());
        let state = started.query["state"].as_str();
        let (uri, cookie) = match case {
            0 => (good, "unknown"),
            1 => (good, other.cookie.as_str()),
            2 => (
                callback(&[("code", "code-0"), ("state", "x"), ("iss", ISSUER)]),
                started.cookie.as_str(),
            ),
            3 => (
                callback(&[("code", "code-0"), ("iss", ISSUER)]),
                started.cookie.as_str(),
            ),
            4 => (
                callback(&[
                    ("code", "code-0"),
                    ("state", state),
                    ("iss", "https://other.test"),
                ]),
                started.cookie.as_str(),
            ),
            5 => (
                callback(&[("code", "code-0"), ("state", state)]),
                started.cookie.as_str(),
            ),
            6 => (
                callback(&[
                    ("error", "access_denied"),
                    ("state", state),
                    ("iss", ISSUER),
                ]),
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
    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    w.come_back(&callback(&[("state", "x")]), &started.cookie)
        .await;
    let after = w.come_back(&back, &started.cookie).await;
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(w.token_requests(), 1);
}

#[tokio::test]
async fn only_a_correct_id_token_of_the_owner_counts() {
    let w = World::new();
    let good = Token::default;
    let bad: Vec<(&str, Token)> = vec![
        (
            "issuer",
            Token {
                issuer: "https://other.test",
                ..good()
            },
        ),
        (
            "audience",
            Token {
                audience: vec!["other"],
                ..good()
            },
        ),
        (
            "second audience",
            Token {
                audience: vec!["client", "other"],
                ..good()
            },
        ),
        (
            "party",
            Token {
                party: Some("other"),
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
                nonce: Some("other".into()),
                ..good()
            },
        ),
        (
            "expired",
            Token {
                expires: 0,
                ..good()
            },
        ),
        (
            "old",
            Token {
                issued: -301,
                ..good()
            },
        ),
        (
            "future",
            Token {
                issued: 61,
                ..good()
            },
        ),
        ("key", Token { key: 1, ..good() }),
        (
            "algorithm",
            Token {
                symmetric: true,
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
    for (what, token) in bad {
        let started = w.start().await;
        let back = w.approve(&started, token);
        let response = w.come_back(&back, &started.cookie).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{what}");
        assert_eq!(cookie_of(&response, SESSION_COOKIE), None);
    }
    assert_eq!((w.sessions(), w.token_requests()), (0, 12));
    w.sign_in().await;
}

#[tokio::test]
async fn the_issuer_must_be_the_configured_one_with_its_present_keys() {
    let w = World::new();
    w.sign_in().await;
    // The start still uses the earlier discovery; the callback must not.
    *w.issuer.published.lock().unwrap() = 1;
    let started = w.start().await;
    let back = w.approve(&started, Token::default());
    let old_key = w.come_back(&back, &started.cookie).await;
    assert_eq!(old_key.status(), StatusCode::UNAUTHORIZED);
    let started = w.start().await;
    let new = Token {
        key: 1,
        ..Token::default()
    };
    let back = w.approve(&started, new);
    let new_key = w.come_back(&back, &started.cookie).await;
    assert_eq!(new_key.status(), StatusCode::SEE_OTHER);

    w.pass(600);
    *w.issuer.name.lock().unwrap() = "https://other.test";
    let begin = || call(w.signin.routes(), Method::GET, SIGN_IN, Ask::default());
    assert_eq!(begin().await.status(), StatusCode::SERVICE_UNAVAILABLE);
    w.pass(5);
    *w.issuer.name.lock().unwrap() = ISSUER;
    *w.issuer.authorize.lock().unwrap() = "http://issuer.test/oidc/authorize";
    assert_eq!(begin().await.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn strangers_cannot_flood_the_issuer_or_push_out_the_owner() {
    let w = World::new();
    *w.issuer.down.lock().unwrap() = true;
    for _ in 0..20 {
        let r = call(w.signin.routes(), Method::GET, SIGN_IN, Ask::default()).await;
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(w.issuer.seen.lock().unwrap().len(), 1);
    *w.issuer.down.lock().unwrap() = false;
    w.pass(5);

    let first = w.start().await;
    w.pass(1);
    let mut last = w.start().await;
    for _ in 0..10_000 {
        last = w.start().await;
    }
    // One failed discovery, then one good one with its keys.
    assert_eq!(w.issuer.seen.lock().unwrap().len(), 3);
    let back = w.approve(&first, Token::default());
    let oldest = w.come_back(&back, &first.cookie).await;
    assert_eq!(oldest.status(), StatusCode::UNAUTHORIZED);
    let back = w.approve(&last, Token::default());
    let newest = w.come_back(&back, &last.cookie).await;
    assert_eq!(newest.status(), StatusCode::SEE_OTHER);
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
    let changes: [fn(&mut Config); 3] = [
        |c| c.owner = "someone".into(),
        |c| c.issuer = "https://other.test".into(),
        |c| c.session_seconds = DAY - 1,
    ];
    for change in changes {
        w.reopen(change);
        assert_eq!(w.who(Ask::default().session(&token)), refused);
    }
    w.reopen(|_| {});
    assert_eq!(w.who(Ask::default().session(&token)), owner());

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
    let changes: [fn(&mut Config); 14] = [
        |c| c.issuer = "http://issuer.test".into(),
        |c| c.issuer = "https://issuer.test?a".into(),
        |c| c.issuer = String::new(),
        |c| c.public_origin = "http://service.test".into(),
        |c| c.public_origin = "https://service.test/".into(),
        |c| c.public_origin = "https://service.test/a".into(),
        |c| c.public_origin = "https://Service.test".into(),
        |c| c.client_id = " ".into(),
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
    fs::write(&secret, "\n").unwrap();
    assert!(open(&w.issuer, config(&w.dir)).is_err());
    fs::write(&secret, SECRET).unwrap();
    mode(&w.dir.path().join("state"), 0o770);
    assert!(open(&w.issuer, config(&w.dir)).is_err());

    let text = r#"{"issuer":"a","client_id":"b","client_secret_file":"c","public_origin":"d","owner":"e","session_seconds":60,"state_dir":"f"}"#;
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
    let full = plain.call(get("/full")).await.unwrap();
    assert_eq!(full.body().len(), 64 * 1024);
    assert!(plain.call(get("/large")).await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    let moved = plain.call(get("/moved")).await.unwrap();
    assert_eq!(moved.status(), StatusCode::FOUND);
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert!(https(true).unwrap().call(get("/full")).await.is_err());
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert!(unix_now() > 1_700_000_000);
}
