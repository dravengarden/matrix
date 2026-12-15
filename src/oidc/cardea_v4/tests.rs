//! Independent request verifier and closed response fixtures modelled on
//! Cardea b86a1501 tools/vnext-identity-integration.mjs.
use super::*;
use std::os::unix::fs::PermissionsExt;

const CALLBACK: &str = "https://matrix.stormbird.xyz/api/auth/providers/cardea/callback";
fn key(index: u8) -> SigningKey {
    SigningKey::from_bytes(&[index; 32])
}
fn x(index: u8) -> String {
    B64.encode(key(index).verifying_key().as_bytes())
}
fn principal() -> String {
    B64.encode([7; 16])
}
fn request_id() -> String {
    B64.encode([4; 32])
}
fn intent() -> String {
    B64.encode([3; 16])
}
fn jti() -> String {
    B64.encode([8; 16])
}
fn kid(index: u8) -> String {
    if index == 1 {
        return B64.encode(Sha256::digest(key(index).verifying_key().as_bytes()));
    }
    format!("key-{index}")
}
fn pin(index: u8, suffix: &str) -> Value {
    json!({"uri":format!("{ISSUER}/jwks{suffix}"),"kid":kid(index),"x":x(index)})
}
fn write(path: &Path, data: &Value) {
    std::fs::write(path, serde_json::to_vec(data).unwrap()).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}
fn config(dir: &Path) -> Value {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let path = dir.join("client");
    write(
        &path,
        &json!({"kty":"OKP","crv":"Ed25519","x":x(1),"d":B64.encode([1;32])}),
    );
    json!({"protocol":"v4","origin":ORIGIN,"issuer":ISSUER,"client_id":principal(),"kid":kid(1),
        "client_private_key_file":path,"account_epoch":1,"key_generation":2,"capability_generation":3,
        "redirect_uri":CALLBACK,"subject":"owner","account":"draven","environment":"test",
        "identity_audience":"app.test","action_audience":"app.test","id_jwks":pin(2,""),
        "access_jwks":pin(3,"/at"),"receipt_jwks":pin(4,"/receipt")})
}
fn fixture() -> OidcProvider {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    write(&path, &config(dir.path()));
    let provider = OidcProvider::load(&path).unwrap();
    *provider.v4().unwrap().fixture.lock() = Some(Worker::default());
    provider
}
fn sign(index: u8, typ: &str, claims: &Value) -> String {
    let header = json!({"alg":"EdDSA","typ":typ,"kid":kid(index)});
    let input = format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(claims.to_string())
    );
    format!(
        "{input}.{}",
        B64.encode(key(index).sign(input.as_bytes()).to_bytes())
    )
}
fn access(time: u64) -> Value {
    let jwk = format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{}"}}"#, x(1));
    json!({"iss":ISSUER,"sub":principal(),"aud":"app.test","scope":"openid","iat":time,"exp":time+300,
        "cnf":{"jkt":B64.encode(Sha256::digest(jwk.as_bytes())),"kid":kid(1)},
        "key_generation":2,"capability_generation":3,"account_epoch":1})
}
fn identity(nonce: &str, time: u64) -> Value {
    json!({"iss":ISSUER,"aud":principal(),"sub":"owner","nonce":nonce,"auth_time":time,
        "request_id":request_id(),"receipt_jti":jti(),"iat":time,"exp":time+300})
}
fn receipt(action: &Action, time: u64) -> Value {
    json!({"version":4,"iss":ISSUER,"sub":"owner","aud":"app.test","principal_id":principal(),
        "principal_generation":2,"capability_generation":3,"account_epoch":1,"request_id":request_id(),
        "kind":"action.execute","action_digest":action.binding(),"ui_digest":digest(b"null"),
        "presentation_mode":"none","decision":"approve","uv_at":time,"jti":jti(),"iat":time,"exp":time+60})
}
fn approval(token: String) -> Approval {
    serde_json::from_value(json!({"request_id":request_id(),"revision":2,"receipt":token})).unwrap()
}

#[derive(Default)]
pub(super) struct Worker {
    par: BTreeMap<String, String>,
    proofs: BTreeSet<String>,
    access: Value,
    introspection_extra: Option<Value>,
    par_sequence: Option<u8>,
    inactive: bool,
    wrong_set: bool,
    lost: bool,
    revoked: bool,
    consumes: usize,
    statuses: usize,
    status_reply: Option<Value>,
    deadline: u64,
}
impl Worker {
    fn proof(&mut self, url: &str, body: &str, jwt: &str) -> Result<()> {
        let (input, sig) = jwt.rsplit_once('.').unwrap();
        let (header, claims) = input.split_once('.').unwrap();
        key(1)
            .verifying_key()
            .verify_strict(input.as_bytes(), &Signature::from_slice(&B64.decode(sig)?)?)?;
        let h: Value = serde_json::from_slice(&B64.decode(header)?)?;
        assert_eq!(
            h,
            json!({"typ":"cardea-assertion+jwt","alg":"EdDSA","kid":kid(1)})
        );
        let c: Value = serde_json::from_slice(&B64.decode(claims)?)?;
        let t = c["iat"].as_u64().unwrap();
        assert!(t.abs_diff(now_seconds()?) <= 10);
        let id = c["jti"].as_str().unwrap();
        assert_eq!(B64.decode(id)?.len(), 16);
        assert!(self.proofs.insert(id.to_owned()));
        assert_eq!(
            c,
            json!({"iss":principal(),"sub":principal(),"htm":"POST","htu":url,"aud":url,
            "jti":id,"iat":t,"exp":t+60,"body_digest":B64.encode(Sha256::digest(body.as_bytes())),
            "key_generation":2,"capability_generation":3,"account_epoch":1})
        );
        Ok(())
    }
    fn form(&mut self, url: &str, body: &str) -> Result<Value> {
        let (prefix, proof) = body.rsplit_once("&client_assertion=").unwrap();
        self.proof(url, prefix, proof)?;
        assert!(prefix.split('&').is_sorted());
        assert!(prefix.contains(
            "client_assertion_type=urn%3Aietf%3Aparams%3Aoauth%3Aclient-assertion-type%3Ajwt-bearer"
        ));
        assert!(prefix.contains("redirect_uri=https%3A%2F%2Fmatrix.stormbird.xyz%2Fapi%2Fauth%2Fproviders%2Fcardea%2Fcallback"));
        let fields: BTreeMap<_, _> = url::form_urlencoded::parse(prefix.as_bytes())
            .into_owned()
            .collect();
        assert_eq!(fields["client_id"], principal());
        if url == format!("{ISSUER}/par") {
            assert_eq!(fields.len(), 9);
            assert_eq!(fields["scope"], "openid");
            assert_eq!(fields["response_type"], "code");
            assert_eq!(fields["code_challenge_method"], "S256");
            self.par = fields;
            let id = if let Some(n) = &mut self.par_sequence {
                *n += 1;
                B64.encode([*n; 32])
            } else {
                request_id()
            };
            return Ok(json!({"request_uri":format!("{PREFIX}{id}"),"expires_in":300}));
        }
        assert_eq!(url, format!("{ISSUER}/token"));
        assert_eq!(fields.len(), 6);
        assert_eq!(fields["grant_type"], "authorization_code");
        assert_eq!(
            B64.encode(Sha256::digest(fields["code_verifier"].as_bytes())),
            self.par["code_challenge"]
        );
        let t = now_seconds()?;
        self.access = access(t);
        Ok(
            json!({"id_token":sign(2,"id+jwt",&identity(&self.par["nonce"],t)),
            "token_type":"PoP","expires_in":300,"access_token":sign(3,"cardea-at+jwt",&self.access)}),
        )
    }
    pub(super) fn respond(&mut self, request: reqwest::Request) -> Result<Vec<u8>> {
        let url = request.url().as_str();
        assert!(url.starts_with(&format!("{ORIGIN}/")));
        if request.method() == reqwest::Method::GET {
            let index = match request.url().path() {
                "/oauth2/v4/jwks" => 2,
                "/oauth2/v4/jwks/at" => 3,
                "/oauth2/v4/jwks/receipt" => {
                    if self.wrong_set {
                        2
                    } else {
                        4
                    }
                }
                _ => panic!("unexpected set"),
            };
            return Ok(serde_json::to_vec(
                &json!({"keys":[{"kid":kid(index),"alg":"EdDSA","kty":"OKP","crv":"Ed25519","use":"sig","x":x(index)}]}),
            )?);
        }
        assert_eq!(request.method(), reqwest::Method::POST);
        let body = std::str::from_utf8(request.body().unwrap().as_bytes().unwrap())?;
        if url.starts_with(ISSUER) {
            assert_eq!(
                request.headers()[CONTENT_TYPE],
                "application/x-www-form-urlencoded"
            );
            assert!(!request.headers().contains_key("Cardea-Assertion"));
            return Ok(serde_json::to_vec(&self.form(url, body)?)?);
        }
        assert_eq!(request.headers()[CONTENT_TYPE], "application/json");
        self.proof(url, body, request.headers()["Cardea-Assertion"].to_str()?)?;
        let b: Value = serde_json::from_str(body)?;
        let answer = match request.url().path() {
            "/v4/introspect" => {
                assert_eq!(b, json!({"token":sign(3,"cardea-at+jwt",&self.access)}));
                let mut live = self.access.clone();
                live["active"] = json!(!self.inactive);
                if let Some(extra) = &self.introspection_extra {
                    live["extra"] = extra.clone();
                }
                live
            }
            "/v4/actions" => {
                let canonical = format!(
                    r#"{{"audience":"app.test","environment":"test","idempotency_id":"{}","kind":"action.execute","parameters":{{"amount":1,"destructive":true,"recipient":"hawk","scope":"binding","target":"plugin","unit":"plugin installation"}},"principal_id":"{}","resource":"install","version":4}}"#,
                    intent(),
                    principal()
                );
                assert_eq!(
                    b,
                    json!({"action":canonical,"action_digest":B64.encode(Sha256::digest(canonical.as_bytes())),"ui_digest":B64.encode(Sha256::digest(b"null"))})
                );
                json!({"request_id":request_id(),"phase":"pending","revision":0})
            }
            path => {
                assert_eq!(
                    b,
                    json!({"intent_id":intent(),"receipt_jti":jti(),"expected_revision":2})
                );
                if path == format!("/v4/review/{}/consume", request_id()) {
                    self.consumes += 1;
                    if self.lost {
                        anyhow::bail!("lost response")
                    }
                } else {
                    assert_eq!(path, format!("/v4/review/{}/status", request_id()));
                    self.statuses += 1;
                    if let Some(reply) = &self.status_reply {
                        return Ok(serde_json::to_vec(reply)?);
                    }
                }
                json!({"intent_id":intent(),"phase":if self.revoked{"voided"}else{"consumed"},"revision":4,"consume_until":self.deadline})
            }
        };
        Ok(serde_json::to_vec(&answer)?)
    }
}

#[test]
fn cardea_v4_closed_startup_and_legacy_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let base = config(tmp.path());
    let path = tmp.path().join("profile");
    for (field, bad) in [
        ("origin", json!("https://other.invalid")),
        ("issuer", json!(ORIGIN)),
        ("client_id", json!("A".repeat(21))),
        ("protocol", json!("legacy")),
        ("kid", json!("")),
        ("account_epoch", json!(0)),
        ("key_generation", json!(0)),
        ("capability_generation", json!(0)),
        ("redirect_uri", json!(format!("{CALLBACK}?a=b"))),
        ("access_jwks", pin(2, "/at")),
        ("id_jwks", pin(2, "/id")),
        ("receipt_jwks", pin(4, "/at")),
        ("client_secret", json!("unused")),
        ("token_endpoint", json!(ORIGIN)),
        ("subject", json!("")),
        ("identity_audience", json!("")),
        ("action_audience", json!("")),
        ("client_private_key_file", json!("relative")),
    ] {
        let mut c = base.clone();
        c[field] = bad;
        write(&path, &c);
        assert!(OidcProvider::load(&path).is_err(), "{field}");
    }
    for field in base.as_object().unwrap().keys() {
        let mut c = base.clone();
        c.as_object_mut().unwrap().remove(field);
        write(&path, &c);
        assert!(OidcProvider::load(&path).is_err(), "{field}");
    }
    let mut c = base.clone();
    c["access_jwks"]["kid"] = json!(kid(4));
    write(&path, &c);
    assert!(OidcProvider::load(&path).is_err());
    let mut legacy = json!({"schema":CONFIG_SCHEMA,"display_name":"Cardea","issuer":ORIGIN,
        "client_id":"legacy","client_key_id":"legacy-key","client_private_key_file":base["client_private_key_file"],
        "id_token_key_id":"id","id_token_public_key_jwk":{"kty":"OKP","crv":"Ed25519","x":x(2)},
        "subject":"owner","account":"draven","redirect_uri":"https://matrix.stormbird.xyz/api/auth/oidc/callback"});
    write(&path, &legacy);
    assert!(OidcProvider::load(&path).unwrap().v4().is_none());
    legacy["protocol"] = json!("legacy");
    write(&path, &legacy);
    assert!(OidcProvider::load(&path).unwrap().v4().is_none());
    legacy["end_session_endpoint"] = json!(format!("{ISSUER}/logout"));
    write(&path, &legacy);
    assert!(OidcProvider::load(&path).is_err());
}

async fn transaction(provider: &OidcProvider) -> Result<OidcTransaction> {
    let transactions = OidcTransactions::default();
    let start = transactions
        .begin(provider, "127.0.0.1".parse()?, AuthorizationTarget::Browser)
        .await?;
    let location = Url::parse(&start.location)?;
    assert_eq!(location.path(), "/oauth2/v4/authorize");
    assert_eq!(location.query_pairs().count(), 2);
    let state = provider.v4().unwrap().fixture.lock().as_ref().unwrap().par["state"].clone();
    let tx = transactions.consume("cardea", &start.cookie_token, &state)?;
    assert!(
        transactions
            .consume("cardea", &start.cookie_token, &state)
            .is_err()
    );
    Ok(tx)
}
async fn store() -> Result<Store> {
    let tmp = tempfile::tempdir()?;
    let store = Store::connect("sqlite::memory:", tmp.path().join("artifacts")).await?;
    store.migrate().await?;
    Ok(store)
}

#[tokio::test]
async fn cardea_v4_signed_login_introspection_and_replay() -> Result<()> {
    let db = store().await?;
    let provider = fixture();
    let p = provider.v4().unwrap();
    let code = B64.encode([5; 32]);
    let tx = transaction(&provider).await?;
    assert!(provider.exchange(&tx, &code).await.is_err());
    assert!(provider.cardea_device_configuration().is_err());
    assert!(!provider.cardea_consumer_passkey_available());
    assert!(provider.rp_logout_location().is_none());
    assert!(
        provider
            .cardea_authorization_post(false, &json!({}))
            .await
            .is_err()
    );
    p.fixture.lock().as_mut().unwrap().inactive = true;
    assert!(p.exchange(&db, &tx, &code).await.is_err());
    p.fixture.lock().as_mut().unwrap().inactive = false;
    let id = p.exchange(&db, &tx, &code).await?;
    assert!(provider.accepts_identity(&id));
    assert!(!OidcProvider::cardea_device_fixture(ORIGIN).accepts_identity(&id));
    assert!(p.exchange(&db, &tx, &code).await.is_err());
    assert_eq!(p.fixture.lock().as_ref().unwrap().proofs.len(), 7);
    Ok(())
}

#[tokio::test]
async fn cardea_v4_independent_identity_and_access_mutations() -> Result<()> {
    let provider = fixture();
    let p = provider.v4().unwrap();
    let tx = transaction(&provider).await?;
    let t = now_seconds()?;
    let id = identity(&tx.nonce, t);
    let at = access(t);
    let check = |i: String, a: String| {
        let tokens: login::Tokens = serde_json::from_value(
            json!({"token_type":"PoP","expires_in":300,"id_token":i,"access_token":a}),
        )
        .unwrap();
        p.validate_pair(&tokens, &tx, t).is_ok()
    };
    let valid_id = || sign(2, "id+jwt", &id);
    let valid_at = || sign(3, "cardea-at+jwt", &at);
    assert!(check(valid_id(), valid_at()));
    for (key, value) in [
        ("nonce", json!("other")),
        ("auth_time", json!(t + 1)),
        ("request_id", json!(B64.encode([9; 32]))),
        ("receipt_jti", json!("short")),
        ("extra", json!(true)),
    ] {
        let mut changed = id.clone();
        changed[key] = value;
        assert!(!check(sign(2, "id+jwt", &changed), valid_at()), "{key}");
    }
    for (key, value) in [
        ("scope", json!("admin")),
        ("cnf", json!({"kid":"other","jkt":"x"})),
        ("key_generation", json!(8)),
        ("account_epoch", json!(8)),
        ("capability_generation", json!(8)),
        ("extra", json!(true)),
    ] {
        let mut changed = at.clone();
        changed[key] = value;
        assert!(
            !check(valid_id(), sign(3, "cardea-at+jwt", &changed)),
            "{key}"
        );
    }
    for (key, value) in [
        ("iss", json!(ORIGIN)),
        ("aud", json!("other")),
        ("sub", json!("other")),
        ("exp", json!(t)),
        ("iat", json!(t + 60)),
    ] {
        let mut changed = id.clone();
        changed[key] = value.clone();
        assert!(!check(sign(2, "id+jwt", &changed), valid_at()), "{key}");
        let mut changed = at.clone();
        changed[key] = value;
        assert!(
            !check(valid_id(), sign(3, "cardea-at+jwt", &changed)),
            "{key}"
        );
    }
    assert!(!check(sign(3, "id+jwt", &id), valid_at()));
    assert!(!check(valid_id(), sign(2, "cardea-at+jwt", &at)));
    assert!(!check(sign(2, "JWT", &id), valid_at()));
    assert!(!check(valid_id(), sign(3, "JWT", &at)));
    assert!(decode_id_token(&valid_id(), ISSUER, &principal(), &tx.nonce, t).is_none());
    p.fixture.lock().as_mut().unwrap().wrong_set = true;
    assert!(p.check_sets().await.is_err());
    Ok(())
}

#[tokio::test]
async fn cardea_v4_review_consume_status_and_single_start() -> Result<()> {
    for (lost, revoked) in [(false, false), (true, false), (false, true)] {
        let provider = fixture();
        let p = provider.v4().unwrap();
        let db = store().await?;
        let a = p.action(&intent(), "install", "plugin", "binding", "hawk")?;
        assert_eq!(p.submit(&db, &intent(), &a).await?, request_id());
        let changed = p.action(&intent(), "install", "plugin", "changed", "hawk")?;
        assert!(p.submit(&db, &intent(), &changed).await.is_err());
        let t = now_seconds()?;
        let claims = receipt(&a, t);
        let ok = approval(sign(4, "cardea-receipt+jwt", &claims));
        assert!(p.consume(&db, &intent(), &changed, &ok).await.is_err());
        {
            let mut guard = p.fixture.lock();
            let w = guard.as_mut().unwrap();
            w.deadline = t + 60;
            w.lost = lost;
            w.revoked = revoked;
        }
        let result = p.consume(&db, &intent(), &a, &ok).await;
        if revoked || lost {
            assert!(result.is_err());
            assert!(
                !db.start_v4_install(&intent(), a.binding(), t as i64)
                    .await?
            );
            if revoked {
                continue;
            }
            p.consume(&db, &intent(), &a, &ok).await?;
        } else {
            result?;
        }
        assert!(
            !db.start_v4_install(&intent(), changed.binding(), t as i64)
                .await?
        );
        assert!(
            db.start_v4_install(&intent(), a.binding(), t as i64)
                .await?
        );
        assert!(
            !db.start_v4_install(&intent(), a.binding(), t as i64)
                .await?
        );
        assert!(p.consume(&db, &intent(), &a, &ok).await.is_err());
        let guard = p.fixture.lock();
        let worker = guard.as_ref().unwrap();
        assert_eq!(worker.consumes, 1);
        assert_eq!(worker.statuses, usize::from(lost));
    }
    Ok(())
}

#[test]
fn cardea_v4_receipt_claims_are_closed() -> Result<()> {
    let provider = fixture();
    let p = provider.v4().unwrap();
    let a = p.action(&intent(), "install", "plugin", "binding", "hawk")?;
    let claims = receipt(&a, 100);
    let valid = |k, typ: &str, c: &Value| p.receipt(&a, &approval(sign(k, typ, c)), 100).is_ok();
    let typ = "cardea-receipt+jwt";
    assert!(valid(4, typ, &claims));
    assert!(!valid(2, typ, &claims));
    assert!(!valid(4, "JWT", &claims));
    for key in claims.as_object().unwrap().keys() {
        let mut c = claims.clone();
        c[key] = match key.as_str() {
            "decision" => json!("deny"),
            "request_id" => json!(B64.encode([7; 32])),
            "uv_at" => json!(101),
            "exp" => json!(99),
            _ if c[key].is_number() => json!(999),
            _ => json!("wrong"),
        };
        assert!(!valid(4, typ, &c), "{key}");
    }
    let mut extra = claims.clone();
    extra["facts_digest"] = json!(a.binding());
    assert!(!valid(4, typ, &extra));
    let mut wrong = claims.clone();
    wrong["key_generation"] = wrong
        .as_object_mut()
        .unwrap()
        .remove("principal_generation")
        .unwrap();
    assert!(!valid(4, typ, &wrong));
    Ok(())
}

#[tokio::test]
async fn cardea_v4_cancelled_request_uri_cannot_be_reused() -> Result<()> {
    let provider = fixture();
    let transactions = OidcTransactions::default();
    let ip = "127.0.0.1".parse()?;
    let start = transactions
        .begin(&provider, ip, AuthorizationTarget::Browser)
        .await?;
    transactions.cancel(&start.cookie_token);
    assert!(
        transactions
            .begin(&provider, ip, AuthorizationTarget::Browser)
            .await
            .is_err()
    );
    Ok(())
}

#[test]
fn cardea_v4_duplicate_claims_and_remote_header_keys_fail_closed() {
    let provider = fixture();
    let pin = &provider.v4().unwrap().config.id_jwks;
    let signed = |h: &str, b: &str| {
        let input = format!("{}.{}", B64.encode(h), B64.encode(b));
        format!(
            "{input}.{}",
            B64.encode(key(2).sign(input.as_bytes()).to_bytes())
        )
    };
    let body = identity("nonce", 100).to_string();
    let header = r#"{"alg":"EdDSA","typ":"id+jwt","kid":"key-2"}"#;
    for jwt in [
        signed(header, &body.replacen('{', r#"{"sub":"owner","#, 1)),
        signed(
            &header.replacen('{', r#"{"jku":"https://example.invalid","#, 1),
            &body,
        ),
        signed(&header.replacen('{', r#"{"kid":"key-2","#, 1), &body),
    ] {
        assert!(verify::<login::Identity>(pin, "id+jwt", &jwt).is_err());
    }
}

#[tokio::test]
async fn cardea_v4_introspection_rejects_unknown_fields_before_login_admission() -> Result<()> {
    let provider = fixture();
    let db = store().await?;
    let p = provider.v4().unwrap();
    let tx = transaction(&provider).await?;
    let code = B64.encode([5; 32]);
    p.fixture.lock().as_mut().unwrap().introspection_extra = Some(json!("unrecognized"));
    assert!(p.exchange(&db, &tx, &code).await.is_err());
    p.fixture.lock().as_mut().unwrap().introspection_extra = None;
    p.exchange(&db, &tx, &code).await?;
    Ok(())
}

#[tokio::test]
async fn cardea_v4_cancelled_browser_handoffs_cannot_exhaust_par() -> Result<()> {
    let provider = fixture();
    let p = provider.v4().unwrap();
    p.fixture.lock().as_mut().unwrap().par_sequence = Some(0);
    let transactions = OidcTransactions::default();
    let handoffs = NativeHandoffs::default();
    let ip = "192.0.2.1".parse()?;
    let code = B64.encode([1; 32]);
    let handoff = B64.encode([2; 32]);
    handoffs.begin_browser("cardea", &code, &handoff)?;
    for i in 0..=MAX_TRANSACTIONS {
        let result = transactions
            .begin(
                &provider,
                ip,
                AuthorizationTarget::BrowserShell {
                    code_challenge: code.clone(),
                    handoff_challenge: handoff.clone(),
                },
            )
            .await;
        if i < MAX_TRANSACTIONS_PER_IP {
            let started = result?;
            assert!(handoffs.begin_browser("cardea", &code, &handoff).is_err());
            transactions.cancel(&started.cookie_token);
        } else {
            assert!(result.is_err());
        }
    }
    assert_eq!(
        p.fixture.lock().as_ref().unwrap().proofs.len(),
        MAX_TRANSACTIONS_PER_IP
    );
    // A full replay cache from other sources must still permit a fresh PAR.
    {
        let mut pushed = p.pushed.lock();
        let now = Instant::now();
        pushed.insert("oldest".into(), now + Duration::from_secs(10));
        while pushed.len() < MAX_TRANSACTIONS {
            let id = pushed.len().to_string();
            pushed.insert(id, now + TRANSACTION_TTL);
        }
    }
    transactions
        .begin(
            &provider,
            "192.0.2.2".parse()?,
            AuthorizationTarget::Browser,
        )
        .await?;
    let pushed = p.pushed.lock();
    assert_eq!(pushed.len(), MAX_TRANSACTIONS);
    assert!(!pushed.contains_key("oldest"));
    Ok(())
}

#[tokio::test]
async fn cardea_v4_consume_retry_after_transport_failure_requires_matching_approved_status()
-> Result<()> {
    let provider = fixture();
    let p = provider.v4().unwrap();
    let db = store().await?;
    let action = p.action(&intent(), "install", "plugin", "binding", "hawk")?;
    p.submit(&db, &intent(), &action).await?;
    let t = now_seconds()?;
    let token = sign(4, "cardea-receipt+jwt", &receipt(&action, t));
    let approved = approval(token.clone());
    {
        let mut guard = p.fixture.lock();
        let w = guard.as_mut().unwrap();
        w.deadline = t + 60;
        w.lost = true;
    }
    assert!(p.consume(&db, &intent(), &action, &approved).await.is_err());
    let status = json!({"phase":"approved","revision":2,"receipt":token});
    for (field, wrong) in [
        ("revision", json!(1)),
        ("receipt", json!("changed")),
        ("phase", json!("pending")),
        ("extra", json!(null)),
        ("intent_id", json!(intent())),
    ] {
        let mut bad = status.clone();
        bad[field] = wrong;
        p.fixture.lock().as_mut().unwrap().status_reply = Some(bad);
        assert!(p.consume(&db, &intent(), &action, &approved).await.is_err());
        assert!(db.v4_intent(&intent()).await?.deadline.is_none());
    }
    {
        let mut guard = p.fixture.lock();
        let w = guard.as_mut().unwrap();
        assert_eq!(w.consumes, 1);
        w.status_reply = Some(status);
        w.lost = false;
    }
    p.consume(&db, &intent(), &action, &approved).await?;
    assert_eq!(p.fixture.lock().as_ref().unwrap().statuses, 6);
    assert_eq!(p.fixture.lock().as_ref().unwrap().consumes, 2);
    assert!(
        db.start_v4_install(&intent(), action.binding(), t as i64)
            .await?
    );
    assert!(
        !db.start_v4_install(&intent(), action.binding(), t as i64)
            .await?
    );
    Ok(())
}
