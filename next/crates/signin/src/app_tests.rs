use super::*;
use sha2::{Digest, Sha256};

const LINK: &str = "https://app.test/return";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

fn enabled() -> World {
    let mut w = World::new();
    w.reopen(|c| c.app_return = Some(LINK.into()));
    w
}

async fn begin(w: &World) -> Started {
    w.start_uri(
        &format!("{SIGN_IN}?app=1&challenge={CHALLENGE}"),
        primary_host(),
    )
    .await
}

async fn issue(w: &World) -> String {
    let start = begin(w).await;
    let back = w.approve(&start, Token::default());
    let ask = primary_host().with(header::COOKIE, format!("__Host-sign-in={}", start.cookie));
    let response = call(w.signin.routes(), Method::GET, &back, ask).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert!(cookie_of(&response, SESSION_COOKIE).is_none());
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(response.headers()[header::REFERRER_POLICY], "no-referrer");
    let to = response.headers()[header::LOCATION].to_str().unwrap();
    let code = to.strip_prefix(&format!("{LINK}#code=")).unwrap();
    assert_eq!(URL_SAFE_NO_PAD.decode(code).unwrap().len(), 32);
    code.into()
}

async fn post(w: &World, ask: Ask, body: String) -> Response {
    let mut request = Request::post("/auth/app").body(Body::from(body)).unwrap();
    *request.headers_mut() = ask.with(header::CONTENT_TYPE, "application/json").headers();
    w.signin.routes().oneshot(request).await.unwrap()
}

fn payload(code: &str, verifier: &str) -> String {
    serde_json::json!({"code":code,"verifier":verifier}).to_string()
}
async fn redeem(w: &World, code: &str, verifier: &str) -> Response {
    post(w, primary_host().origin(ORIGIN), payload(code, verifier)).await
}

#[tokio::test]
async fn only_one_app_gets_the_session() {
    let w = enabled();
    assert_eq!(URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER)), CHALLENGE);
    let code = issue(&w).await;
    assert_eq!(w.sessions(), 0);
    w.pass(59);
    let (a, b) = tokio::join!(redeem(&w, &code, VERIFIER), redeem(&w, &code, VERIFIER));
    let (ok, bad) = if a.status().is_success() {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(ok.status(), StatusCode::NO_CONTENT);
    let token = cookie_of(&ok, SESSION_COOKIE).unwrap();
    assert_eq!(w.who(primary_host().session(&token)), owner());
    assert_eq!(bad.status(), StatusCode::CONFLICT);
    assert!(cookie_of(&bad, SESSION_COOKIE).is_none());
    assert_eq!(w.sessions(), 1);
}

#[tokio::test]
async fn disabled_or_incomplete_never_starts_browser_login() {
    let w = World::new();
    let path = format!("{SIGN_IN}?app=1&challenge={CHALLENGE}");
    assert!(
        call(w.signin.routes(), Method::GET, &path, primary_host())
            .await
            .status()
            .is_client_error()
    );
    assert_eq!(
        redeem(&w, CHALLENGE, VERIFIER).await.status(),
        StatusCode::NOT_FOUND
    );
    assert!(w.issuer.pushed.lock().unwrap().is_empty());
    let w = enabled();
    for query in [
        "app=1",
        "challenge=a",
        "app=1&challenge=short",
        "app=2&challenge=x",
        &format!("app=1&challenge={CHALLENGE}&return=evil"),
        &format!("app=1&app=1&challenge={CHALLENGE}"),
    ] {
        let r = call(
            w.signin.routes(),
            Method::GET,
            &format!("{SIGN_IN}?{query}"),
            primary_host(),
        )
        .await;
        assert!(r.status().is_client_error(), "{query}");
    }
    assert!(w.issuer.pushed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn wrong_app_origin_and_ambiguous_requests_get_no_session() {
    let mut w = enabled();
    let other = "https://second.test";
    w.signin = w.signin.with_origins(vec![other.into()]).unwrap();
    let code = issue(&w).await;
    let body = payload(&code, VERIFIER);
    for ask in [
        primary_host(),
        primary_host().origin(other),
        Ask::default()
            .with(header::HOST, "second.test")
            .origin(other),
        primary_host().origin(ORIGIN).bearer("fixture"),
    ] {
        let r = post(&w, ask, body.clone()).await;
        assert!(r.status().is_client_error());
        assert!(cookie_of(&r, SESSION_COOKIE).is_none());
    }
    for bad in [
        payload(&code, &"x".repeat(43)),
        payload(&code, "short"),
        payload(CHALLENGE, VERIFIER),
        format!(r#"{{"code":"{code}","verifier":"{VERIFIER}","unexpected":1}}"#),
        format!(r#"{{"code":"{code}","code":"{code}","verifier":"{VERIFIER}"}}"#),
    ] {
        let r = post(&w, primary_host().origin(ORIGIN), bad).await;
        assert!(r.status().is_client_error());
        assert!(cookie_of(&r, SESSION_COOKIE).is_none());
        let bytes = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(!text.contains(&code) && !text.contains(VERIFIER));
    }
    assert_eq!(w.sessions(), 0);
    assert_eq!(
        redeem(&w, &code, VERIFIER).await.status(),
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn app_code_expires_at_sixty_seconds_and_is_lost_on_restart() {
    let mut w = enabled();
    let expired = issue(&w).await;
    w.pass(60);
    assert!(
        redeem(&w, &expired, VERIFIER)
            .await
            .status()
            .is_client_error()
    );
    let lost = issue(&w).await;
    w.reopen(|c| c.app_return = Some(LINK.into()));
    assert!(redeem(&w, &lost, VERIFIER).await.status().is_client_error());
    assert_eq!(w.sessions(), 0);
}

#[tokio::test]
async fn app_requires_issuer_approval_for_the_owner() {
    let w = enabled();
    let start = begin(&w).await;
    let back = w.approve(
        &start,
        Token {
            subject: "different",
            ..Token::default()
        },
    );
    let r = w.come_back(&back, &start.cookie).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert!(!r.headers().contains_key(header::LOCATION));
    assert_eq!(w.sessions(), 0);
}

#[test]
fn only_a_fixed_https_return_is_configurable() {
    let w = World::new();
    for bad in [
        "http://app.test/return",
        "invalid",
        "https://user@app.test/return",
        "https://app.test/return?to=x",
        "https://app.test/return#x",
        "https://*.test/return",
    ] {
        let mut c = config(&w.dir);
        c.app_return = Some(bad.into());
        assert!(open(&w.issuer, c).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn invalid_exchange_has_a_fixed_reason() {
    let w = enabled();
    let r = post(
        &w,
        primary_host().origin(ORIGIN),
        r#"{"code":"private","verifier":"private","extra":1}"#.into(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let bytes = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(value["reason"].is_string());
    assert!(!value.to_string().contains("private"));
}

#[tokio::test]
async fn additional_origin_app_and_browser_have_independent_sessions() {
    let mut w = enabled();
    let browser = w.sign_in().await;
    let origin = "https://second.test:8443";
    w.signin = w.signin.with_origins(vec![origin.into()]).unwrap();
    w.issuer
        .principal
        .lock()
        .unwrap()
        .callbacks
        .push(format!("{origin}{CALLBACK}"));
    let at = || Ask::default().with(header::HOST, "second.test:8443");
    let start = w
        .start_uri(&format!("{SIGN_IN}?app=1&challenge={CHALLENGE}"), at())
        .await;
    let back = w.approve(&start, Token::default());
    let r = call(
        w.signin.routes(),
        Method::GET,
        &back,
        at().with(header::COOKIE, format!("__Host-sign-in={}", start.cookie)),
    )
    .await;
    let code = r.headers()[header::LOCATION]
        .to_str()
        .unwrap()
        .strip_prefix(&format!("{LINK}#code="))
        .unwrap();
    let accepted = post(&w, at().origin(origin), payload(code, VERIFIER)).await;
    let token = cookie_of(&accepted, SESSION_COOKIE).unwrap();
    assert_eq!(w.who(at().session(&token)), owner());
    assert!(w.who(primary_host().session(&token)).is_err());
    let end = call(
        w.signin.routes(),
        Method::POST,
        SIGN_OUT,
        at().origin(origin).session(&token),
    )
    .await;
    assert_eq!(end.status(), StatusCode::NO_CONTENT);
    assert!(w.who(at().session(&token)).is_err());
    assert_eq!(w.who(primary_host().session(&browser)), owner());
}
