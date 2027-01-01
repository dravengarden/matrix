//! Independent request verifier and closed response fixtures modelled on
//! Cardea v4 Phase 2 (`bb74850ac54ff0b2ee7fb2108ecdcf7fac655302`).
use super::*;
mod standard;
use cardea_core::{
    kernel_v4::{
        assertion_v5::{AccessTokenV5, ConfirmationV5},
        audience::ReviewEnvironment,
        codecs::Codec,
        hybrid::{
            Context, JOSE_ALG, PublicJwk as HybridPublicJwk, PublicKey as HybridPublicKey,
            SEED_LEN, SigningKey as HybridSigningKey, SigningSet, sign_jws, verify_jws,
        },
    },
    review_v4::{
        ActionV2, ConsumerClaims, ConsumerV2, DecisionV2, PresentationMode, PurposeV2, ReceiptBody,
        ReceiptGrant, ReceiptV5, VerdictV4, digest_v4,
    },
};
use cardea_oidc_client::{
    actions::{ActionOutcome, ActionPhase, ActionStatusResponse},
    v4::V4_ISSUER,
};
use std::os::unix::fs::PermissionsExt;

const CALLBACK: &str = "https://matrix.stormbird.xyz/api/auth/providers/cardea/callback";
const MATRIX_AUD: &str = "https://matrix.stormbird.xyz";

fn seed(tag: u8) -> [u8; SEED_LEN] {
    let mut s = [0u8; SEED_LEN];
    for (i, b) in s.iter_mut().enumerate() {
        *b = tag.wrapping_mul(37).wrapping_add(i as u8);
    }
    s
}

fn rnd(tag: u8) -> [u8; 32] {
    let mut r = [0u8; 32];
    for (i, b) in r.iter_mut().enumerate() {
        *b = tag.wrapping_mul(53).wrapping_add(i as u8);
    }
    r
}

fn hybrid_key(tag: u8) -> HybridSigningKey {
    HybridSigningKey::from_seed(&seed(tag))
}

fn hybrid_pub(tag: u8) -> HybridPublicKey {
    let sk = hybrid_key(tag);
    HybridPublicKey::from_bytes(sk.alg(), sk.public_key()).unwrap()
}

fn pub_b64(tag: u8) -> String {
    B64.encode(hybrid_key(tag).public_key())
}

fn kid(tag: u8) -> String {
    hybrid_key(tag).key_id()
}

fn principal_bytes() -> [u8; 16] {
    [7u8; 16]
}

fn principal() -> String {
    B64.encode(principal_bytes())
}

fn request_id_bytes() -> [u8; 32] {
    [4u8; 32]
}

fn request_id() -> String {
    B64.encode(request_id_bytes())
}

fn intent() -> String {
    B64.encode([3u8; 16])
}

fn jti_bytes() -> [u8; 16] {
    [8u8; 16]
}

fn jti() -> String {
    B64.encode(jti_bytes())
}

fn digest_fixture(tag: u8) -> String {
    B64.encode([tag; 32])
}

fn pin(tag: u8, suffix: &str) -> Value {
    json!({
        "uri": format!("{ISSUER}/jwks{suffix}"),
        "kid": kid(tag),
        "alg": JOSE_ALG,
        "pub": pub_b64(tag),
    })
}

fn write_json(path: &Path, data: &Value) {
    std::fs::write(path, serde_json::to_vec(data).unwrap()).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn write_seed(path: &Path, text: &[u8]) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn config(dir: &Path) -> Value {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let path = dir.join("client");
    write_seed(&path, B64.encode(seed(1)).as_bytes());
    json!({
        "protocol": "v4",
        "origin": ORIGIN,
        "issuer": ISSUER,
        "client_id": principal(),
        "kid": kid(1),
        "public_key": pub_b64(1),
        "client_private_key_file": path,
        "account_epoch": 1,
        "key_generation": 2,
        "capability_generation": 3,
        "redirect_uri": CALLBACK,
        "subject": "owner",
        "account": "draven",
        "identity_audience": MATRIX_AUD,
        "action_audience": MATRIX_AUD,
        "id_jwks": pin(2, ""),
        "access_jwks": pin(3, "/at"),
        "receipt_jwks": pin(4, "/receipt"),
    })
}

fn fixture() -> OidcProvider {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    write_json(&path, &config(dir.path()));
    let provider = OidcProvider::load(&path).unwrap();
    *provider.v4().unwrap().fixture.lock() = Some(Worker::default());
    provider
}

fn sign_hybrid(tag: u8, typ: &str, claims: &Value) -> String {
    let sk = hybrid_key(tag);
    sign_jws(&sk, typ, &serde_json::to_vec(claims).unwrap(), &rnd(tag))
}

fn sign_raw_hybrid(tag: u8, header: &str, body: &str) -> String {
    let sk = hybrid_key(tag);
    let input = format!("{}.{}", B64.encode(header), B64.encode(body));
    let sig = sk.sign(Context::Jws, input.as_bytes(), &rnd(tag));
    format!("{input}.{}", B64.encode(sig))
}

fn sign_eddsa(tag: u8, typ: &str, claims: &Value) -> String {
    let ed = ed25519_dalek::SigningKey::from_bytes(&[tag; 32]);
    let header = json!({"alg": "EdDSA", "typ": typ, "kid": kid(tag)});
    let input = format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(claims.to_string())
    );
    format!(
        "{input}.{}",
        B64.encode(ed.sign(input.as_bytes()).to_bytes())
    )
}

fn access_claims(time: u64) -> Value {
    let at = AccessTokenV5 {
        iss: V4_ISSUER.into(),
        sub: principal(),
        aud: MATRIX_AUD.into(),
        scope: "openid".into(),
        iat: time as i64,
        exp: (time + 300) as i64,
        key_generation: 2,
        capability_generation: 3,
        account_epoch: 1,
        cnf: ConfirmationV5 { kid: kid(1) },
    };
    serde_json::to_value(at).unwrap()
}

fn identity_claims(nonce: &str, time: u64) -> Value {
    json!({
        "iss": ISSUER,
        "aud": principal(),
        "sub": "owner",
        "nonce": nonce,
        "auth_time": time,
        "request_id": request_id(),
        "receipt_jti": jti(),
        "iat": time,
        "exp": time + 300,
    })
}

fn receipt_facts(action: &Action, time: u64) -> (DecisionV2, ReceiptGrant<'static>, ReceiptBody) {
    let approved = action.action_v2().as_approved();
    let approved_digest = approved.digest().unwrap();
    let (_, canonical) = ActionV2::parse(&serde_json::to_vec(action.action_v2()).unwrap()).unwrap();
    let action_digest = Sha256::digest(canonical).into();
    let decision = DecisionV2 {
        purpose: PurposeV2::ActionAuthorize,
        account_epoch: 1,
        request_id: request_id_bytes(),
        requester_id: principal_bytes(),
        requester_key_generation: 2,
        requester_capability_generation: 3,
        consumer: Some(ConsumerV2 {
            id: principal_bytes(),
            key_generation: 2,
            capability_generation: 3,
            catalog_digest: [0x11; 32],
            operation_digest: [0x22; 32],
        }),
        environment: ReviewEnvironment::Production,
        pending_deadline: time + 300,
        action_digest,
        ui_digest: Sha256::digest(b"null").into(),
        approved_digest,
        presentation_mode: PresentationMode::None,
        decision: VerdictV4::Approve,
    };
    let grant = ReceiptGrant {
        subject: "owner",
        audience: MATRIX_AUD,
        uv_at: time as i64,
        approval_time: time as i64,
        lifetime_secs: 120,
        jti: jti_bytes(),
    };
    let body = ReceiptBody::ActionAuthorize {
        consumer: ConsumerClaims {
            id: principal(),
            key_generation: 2,
            capability_generation: 3,
            catalog_digest: B64.encode([0x11; 32]),
            operation_digest: B64.encode([0x22; 32]),
        },
        operation: action.operation().to_owned(),
        resource: action.action_v2().resource.clone(),
        approved,
    };
    (decision, grant, body)
}

fn receipt_v5(action: &Action, time: u64, r_tag: u8) -> (String, ReceiptV5) {
    let (decision, grant, body) = receipt_facts(action, time);
    let receipt = ReceiptV5::issue(&decision, &grant, body).unwrap();
    let canonical = receipt.canonical().unwrap();
    let token = sign_jws(
        &hybrid_key(4),
        SigningSet::Receipt.typ(),
        &canonical,
        &rnd(r_tag),
    );
    (token, receipt)
}

fn sample_install_action(p: &Profile) -> Action {
    p.plugin_install_action(
        &intent(),
        "hawk",
        "codex",
        "1.2.3",
        &digest_fixture(0xaa),
        &digest_fixture(0xbb),
        &digest_fixture(0xcc),
    )
    .unwrap()
}

fn explicit_approval(token: String) -> Approval {
    serde_json::from_value(json!({
        "request_id": request_id(),
        "revision": 2,
        "receipt": token,
    }))
    .unwrap()
}

fn approved_status(token: &str, revision: u64, time: u64) -> Value {
    json!({
        "phase": "approved",
        "revision": revision,
        "outcome": "once",
        "deadline": time + 120,
        "receipt": token,
    })
}

fn polled_approval() -> Approval {
    serde_json::from_value(json!({"request_id": request_id()})).unwrap()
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
    eddsa_jwks: bool,
    rotating: bool,
    positional_cnf: bool,
    lost: bool,
    consumed_on_server: bool,
    revoked: bool,
    consumes: usize,
    reconciles: usize,
    statuses: usize,
    status_reply: Option<Value>,
    unreachable: bool,
    approved_digest: String,
    deadline: i64,
}

impl Worker {
    fn proof(&mut self, url: &str, body: &str, jwt: &str) -> Result<()> {
        let payload = verify_jws(jwt, "cardea-assertion+jwt", &[hybrid_pub(1)])
            .map_err(|_| anyhow::anyhow!("bad hybrid assertion"))?;
        let header_b64 = jwt.split('.').next().unwrap();
        let h: Value = serde_json::from_slice(&B64.decode(header_b64)?)?;
        assert_eq!(
            h,
            json!({"typ": "cardea-assertion+jwt", "alg": JOSE_ALG, "kid": kid(1)})
        );
        let c: Value = serde_json::from_slice(&payload)?;
        let t = c["iat"].as_i64().unwrap();
        assert!(t.abs_diff(now_seconds()? as i64) <= 10);
        let id = c["jti"].as_str().unwrap();
        assert_eq!(B64.decode(id)?.len(), 16);
        assert!(self.proofs.insert(id.to_owned()));
        assert_eq!(
            c,
            json!({
                "iss": principal(),
                "sub": principal(),
                "htm": "POST",
                "htu": url,
                "aud": url,
                "jti": id,
                "iat": t,
                "exp": t + 60,
                "body_digest": digest_v4(body.as_bytes()),
                "key_generation": 2,
                "capability_generation": 3,
                "account_epoch": 1,
            })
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
            return Ok(json!({"request_uri": format!("{PREFIX}{id}"), "expires_in": 300}));
        }
        assert_eq!(url, format!("{ISSUER}/token"));
        assert_eq!(fields.len(), 6);
        assert_eq!(fields["grant_type"], "authorization_code");
        assert_eq!(
            B64.encode(Sha256::digest(fields["code_verifier"].as_bytes())),
            self.par["code_challenge"]
        );
        let t = now_seconds()?;
        self.access = access_claims(t);
        Ok(json!({
            "id_token": sign_hybrid(2, "id+jwt", &identity_claims(&self.par["nonce"], t)),
            "token_type": "PoP",
            "expires_in": 300,
            "access_token": sign_hybrid(3, "cardea-at+jwt", &self.access),
        }))
    }

    pub(super) fn respond(&mut self, request: reqwest::Request) -> Result<Vec<u8>> {
        let url = request.url().as_str();
        assert!(url.starts_with(&format!("{ORIGIN}/")));
        if request.method() == reqwest::Method::GET {
            if self.eddsa_jwks {
                let ed = ed25519_dalek::SigningKey::from_bytes(&[2; 32]);
                return Ok(serde_json::to_vec(&json!({
                    "keys": [{
                        "kid": kid(2),
                        "alg": "EdDSA",
                        "kty": "OKP",
                        "crv": "Ed25519",
                        "use": "sig",
                        "x": B64.encode(ed.verifying_key().as_bytes()),
                    }]
                }))?);
            }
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
            let mut keys = vec![HybridPublicJwk::new(&hybrid_pub(index))];
            if self.rotating {
                keys.insert(0, HybridPublicJwk::new(&hybrid_pub(index + 10)));
            }
            return Ok(serde_json::to_vec(&json!({"keys": keys}))?);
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
                let token = b["token"].as_str().unwrap();
                let verified = verify_jws(token, "cardea-at+jwt", &[hybrid_pub(3)]).unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&verified)?, self.access);
                let mut live = self.access.clone();
                live["active"] = json!(!self.inactive);
                if self.positional_cnf {
                    live["cnf"] = json!([kid(1)]);
                }
                if let Some(extra) = &self.introspection_extra {
                    live["extra"] = extra.clone();
                }
                live
            }
            "/v4/actions" => {
                let action_str = b["action"].as_str().unwrap();
                let (parsed, canonical) = ActionV2::parse(action_str.as_bytes()).unwrap();
                assert_eq!(parsed.version, 2);
                assert_eq!(parsed.audience, MATRIX_AUD);
                assert_eq!(parsed.principal_id, principal());
                assert!(!action_str.contains("\"environment\""));
                assert_eq!(b["action_digest"], digest_v4(&canonical));
                assert_eq!(b["ui_digest"], digest_v4(b"null"));
                self.approved_digest = B64.encode(parsed.as_approved().digest().unwrap());
                json!({"request_id": request_id(), "phase": "pending", "revision": 0})
            }
            path if path == format!("/v4/actions/{}/status", request_id()) => {
                assert_eq!(body, "{}");
                self.statuses += 1;
                if self.unreachable {
                    return Err(anyhow::anyhow!("no answer").context(Unavailable));
                }
                if let Some(reply) = &self.status_reply {
                    return Ok(serde_json::to_vec(reply)?);
                }
                json!({
                    "phase": if self.revoked { "voided" } else { "consumed" },
                    "revision": 4,
                    "outcome": "once",
                    "deadline": self.deadline,
                })
            }
            path if path == format!("/v4/actions/{}/consume", request_id()) => {
                assert_eq!(
                    b,
                    json!({
                        "approved_digest": self.approved_digest,
                        "expected_revision": 2,
                        "intent_id": intent(),
                        "receipt_jti": jti(),
                    })
                );
                self.consumes += 1;
                if self.lost {
                    return Err(anyhow::anyhow!("lost response").context(Unavailable));
                }
                self.consumed_on_server = !self.revoked;
                json!({
                    "phase": if self.revoked { "voided" } else { "consumed" },
                    "revision": 4,
                    "consumed": !self.revoked,
                    "intent_id": intent(),
                    "receipt_jti": jti(),
                    "approved_digest": self.approved_digest,
                    "consumed_at": self.deadline - 120,
                    "deadline": self.deadline,
                })
            }
            path if path == format!("/v4/actions/{}/reconcile", request_id()) => {
                assert_eq!(
                    b,
                    json!({
                        "intent_id": intent(),
                        "receipt_jti": jti(),
                    })
                );
                self.reconciles += 1;
                if self.consumed_on_server {
                    json!({
                        "phase": "consumed",
                        "revision": 4,
                        "consumed": true,
                        "intent_id": intent(),
                        "receipt_jti": jti(),
                        "approved_digest": self.approved_digest,
                        "consumed_at": self.deadline - 120,
                        "deadline": self.deadline,
                    })
                } else {
                    json!({"consumed": false})
                }
            }
            other => panic!("unexpected path {other}"),
        };
        Ok(serde_json::to_vec(&answer)?)
    }
}

#[test]
fn cardea_v4_closed_startup_and_legacy_isolation() {
    let tmp = tempfile::tempdir().unwrap();
    let base = config(tmp.path());
    let path = tmp.path().join("profile");

    // Verify all three seed encodings work: base64url, hex, raw 64 bytes.
    write_json(&path, &base);
    assert!(OidcProvider::load(&path).unwrap().v4().is_some());

    let hex_path = tmp.path().join("client-hex");
    let hex_seed: String = seed(1).iter().map(|b| format!("{b:02x}")).collect();
    write_seed(&hex_path, format!("{hex_seed}\n").as_bytes());
    let mut with_hex = base.clone();
    with_hex["client_private_key_file"] = json!(hex_path);
    write_json(&path, &with_hex);
    assert!(OidcProvider::load(&path).unwrap().v4().is_some());

    let raw_path = tmp.path().join("client-raw");
    write_seed(&raw_path, &seed(1));
    let mut with_raw = base.clone();
    with_raw["client_private_key_file"] = json!(raw_path);
    write_json(&path, &with_raw);
    assert!(OidcProvider::load(&path).unwrap().v4().is_some());

    // Optional matching environment is accepted; mismatched environment is refused.
    let mut with_env = base.clone();
    with_env["environment"] = json!("production");
    write_json(&path, &with_env);
    assert!(OidcProvider::load(&path).unwrap().v4().is_some());
    with_env["environment"] = json!("development");
    write_json(&path, &with_env);
    assert!(OidcProvider::load(&path).is_err());

    // Legacy Ed25519 JWK private key file is refused in v4 Phase 2.
    let ed_key = tmp.path().join("legacy-ed25519-key");
    let ed_sk = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let ed_x = B64.encode(ed_sk.verifying_key().as_bytes());
    write_json(
        &ed_key,
        &json!({"kty": "OKP", "crv": "Ed25519", "x": ed_x, "d": B64.encode([9; 32])}),
    );
    let mut with_legacy_key = base.clone();
    with_legacy_key["client_private_key_file"] = json!(ed_key);
    write_json(&path, &with_legacy_key);
    assert!(OidcProvider::load(&path).is_err());

    // Duplicate halves in 64-byte seed are refused.
    let dup_path = tmp.path().join("dup-seed");
    let dup_seed = [0x42u8; SEED_LEN];
    let dup_sk = HybridSigningKey::from_seed(&dup_seed);
    write_seed(&dup_path, B64.encode(dup_seed).as_bytes());
    let mut with_dup = base.clone();
    with_dup["client_private_key_file"] = json!(dup_path);
    with_dup["kid"] = json!(dup_sk.key_id());
    with_dup["public_key"] = json!(B64.encode(dup_sk.public_key()));
    write_json(&path, &with_dup);
    assert!(OidcProvider::load(&path).is_err());

    let mut eddsa_pin = pin(2, "");
    eddsa_pin["alg"] = json!("EdDSA");
    let mut wrong_kty_pin = pin(2, "");
    wrong_kty_pin["kty"] = json!("OKP");
    let mut wrong_use_pin = pin(2, "");
    wrong_use_pin["use"] = json!("enc");

    for (field, bad) in [
        ("origin", json!("https://other.invalid")),
        ("issuer", json!(ORIGIN)),
        ("client_id", json!("A".repeat(21))),
        ("protocol", json!("legacy")),
        ("kid", json!("")),
        ("kid", json!(kid(2))),
        ("public_key", json!(pub_b64(2))),
        ("account_epoch", json!(0)),
        ("key_generation", json!(0)),
        ("capability_generation", json!(0)),
        ("redirect_uri", json!(format!("{CALLBACK}?a=b"))),
        ("id_jwks", eddsa_pin),
        ("id_jwks", wrong_kty_pin),
        ("id_jwks", wrong_use_pin),
        ("access_jwks", pin(2, "/at")),
        ("access_jwks", pin(1, "/at")),
        ("id_jwks", pin(2, "/id")),
        ("receipt_jwks", pin(4, "/at")),
        ("client_secret", json!("unused")),
        ("token_endpoint", json!(ORIGIN)),
        ("subject", json!("")),
        ("identity_audience", json!("")),
        ("identity_audience", json!("app.test")),
        ("action_audience", json!("")),
        ("action_audience", json!(ORIGIN)),
        ("client_private_key_file", json!("relative")),
    ] {
        let mut c = base.clone();
        c[field] = bad;
        write_json(&path, &c);
        assert!(OidcProvider::load(&path).is_err(), "{field}");
    }

    for field in base.as_object().unwrap().keys() {
        let mut c = base.clone();
        c.as_object_mut().unwrap().remove(field);
        write_json(&path, &c);
        assert!(OidcProvider::load(&path).is_err(), "{field}");
    }

    // Legacy config still loads cleanly and rejects v4 endpoints.
    let mut legacy = json!({
        "schema": CONFIG_SCHEMA,
        "display_name": "Cardea",
        "issuer": ORIGIN,
        "client_id": "legacy",
        "client_key_id": "legacy-key",
        "client_private_key_file": ed_key,
        "id_token_key_id": "id",
        "id_token_public_key_jwk": {"kty": "OKP", "crv": "Ed25519", "x": ed_x},
        "subject": "owner",
        "account": "draven",
        "redirect_uri": "https://matrix.stormbird.xyz/api/auth/oidc/callback",
    });
    write_json(&path, &legacy);
    assert!(OidcProvider::load(&path).unwrap().v4().is_none());
    legacy["protocol"] = json!("legacy");
    write_json(&path, &legacy);
    assert!(OidcProvider::load(&path).unwrap().v4().is_none());
    legacy["end_session_endpoint"] = json!(format!("{ISSUER}/logout"));
    write_json(&path, &legacy);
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
    let id = identity_claims(&tx.nonce, t);
    let at = access_claims(t);
    let check = |i: String, a: String| {
        let tokens: login::Tokens = serde_json::from_value(json!({
            "token_type": "PoP",
            "expires_in": 300,
            "id_token": i,
            "access_token": a,
        }))
        .unwrap();
        p.validate_pair(&tokens, &tx, t).is_ok()
    };
    let valid_id = || sign_hybrid(2, "id+jwt", &id);
    let valid_at = || sign_hybrid(3, "cardea-at+jwt", &at);
    assert!(check(valid_id(), valid_at()));

    // EdDSA tokens are rejected even with valid Ed25519 signatures.
    assert!(!check(sign_eddsa(2, "id+jwt", &id), valid_at()));
    assert!(!check(valid_id(), sign_eddsa(3, "cardea-at+jwt", &at)));

    // Oversized tokens (> 12,288 B) are rejected.
    let huge = "a".repeat(Codec::Header.ceiling() + 1);
    assert!(!check(huge.clone(), valid_at()));
    assert!(!check(valid_id(), huge));

    for (key, value) in [
        ("nonce", json!("other")),
        ("auth_time", json!(t + 1)),
        ("request_id", json!(B64.encode([9; 32]))),
        ("receipt_jti", json!("short")),
        ("extra", json!(true)),
    ] {
        let mut changed = id.clone();
        changed[key] = value;
        assert!(
            !check(sign_hybrid(2, "id+jwt", &changed), valid_at()),
            "{key}"
        );
    }

    // cnf must be { kid } ONLY — jkt or wrong kid is rejected.
    for (key, value) in [
        ("scope", json!("admin")),
        ("cnf", json!({"kid": kid(2)})),
        ("cnf", json!({"kid": kid(1), "jkt": B64.encode([1u8; 32])})),
        ("key_generation", json!(8)),
        ("account_epoch", json!(8)),
        ("capability_generation", json!(8)),
        ("extra", json!(true)),
    ] {
        let mut changed = at.clone();
        changed[key] = value;
        assert!(
            !check(valid_id(), sign_hybrid(3, "cardea-at+jwt", &changed)),
            "{key}"
        );
    }

    for (key, value) in [
        ("iss", json!(ORIGIN)),
        ("aud", json!("https://other.stormbird.xyz")),
        ("sub", json!("other")),
        ("exp", json!(t)),
        ("iat", json!(t + 60)),
    ] {
        let mut changed = id.clone();
        changed[key] = value.clone();
        assert!(
            !check(sign_hybrid(2, "id+jwt", &changed), valid_at()),
            "{key}"
        );
        let mut changed = at.clone();
        changed[key] = value;
        assert!(
            !check(valid_id(), sign_hybrid(3, "cardea-at+jwt", &changed)),
            "{key}"
        );
    }

    // Cross-set and wrong-typ refusals.
    assert!(!check(sign_hybrid(3, "id+jwt", &id), valid_at()));
    assert!(!check(valid_id(), sign_hybrid(2, "cardea-at+jwt", &at)));
    assert!(!check(sign_hybrid(2, "JWT", &id), valid_at()));
    assert!(!check(valid_id(), sign_hybrid(3, "JWT", &at)));
    assert!(decode_id_token(&valid_id(), ISSUER, &principal(), &tx.nonce, t).is_none());

    // Live JWKS checks reject overlapping sets AND EdDSA keys.
    p.fixture.lock().as_mut().unwrap().wrong_set = true;
    assert!(p.check_sets().await.is_err());
    p.fixture.lock().as_mut().unwrap().wrong_set = false;
    p.fixture.lock().as_mut().unwrap().eddsa_jwks = true;
    assert!(p.check_sets().await.is_err());
    Ok(())
}

#[tokio::test]
async fn cardea_v4_review_consume_status_and_single_start() -> Result<()> {
    for (lost, revoked) in [(false, false), (true, false), (false, true)] {
        let provider = fixture();
        let p = provider.v4().unwrap();
        let db = store().await?;
        let a = sample_install_action(p);
        assert_eq!(p.submit(&db, &intent(), &a).await?, request_id());
        let changed = p.plugin_install_action(
            &intent(),
            "hawk",
            "codex",
            "1.2.4",
            &digest_fixture(0xaa),
            &digest_fixture(0xbb),
            &digest_fixture(0xcc),
        )?;
        assert!(p.submit(&db, &intent(), &changed).await.is_err());
        let t = now_seconds()?;
        let (token, _) = receipt_v5(&a, t, 40);
        let ok = explicit_approval(token.clone());
        assert!(p.consume(&db, &intent(), &changed, &ok).await.is_err());
        {
            let mut guard = p.fixture.lock();
            let w = guard.as_mut().unwrap();
            w.deadline = (t + 120) as i64;
            w.status_reply = Some(approved_status(&token, 2, t));
            w.lost = lost;
            w.consumed_on_server = lost && !revoked;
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
            // Retry recovers via /reconcile when Cardea already committed the consume!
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
        assert_eq!(worker.reconciles, usize::from(lost));
    }
    Ok(())
}

#[tokio::test]
async fn cardea_v4_all_five_catalog_operations_end_to_end() -> Result<()> {
    let provider = fixture();
    let p = provider.v4().unwrap();
    let actions = [
        sample_install_action(p),
        p.preference_update_action(&intent(), "trash", &digest_fixture(0x11))?,
        p.blueprint_commit_action(&intent(), &digest_fixture(0x22))?,
        p.agent_replace_action(&intent(), "agent-1", &digest_fixture(0x33))?,
        p.agent_patch_action(&intent(), "agent-2", &digest_fixture(0x44))?,
    ];
    for action in actions {
        let db = store().await?;
        *p.fixture.lock() = Some(Worker::default());
        assert_eq!(p.submit(&db, &intent(), &action).await?, request_id());
        let t = now_seconds()?;
        let (token, _) = receipt_v5(&action, t, 60);
        {
            let mut guard = p.fixture.lock();
            let w = guard.as_mut().unwrap();
            w.deadline = (t + 120) as i64;
            w.status_reply = Some(json!({
                "phase": "approved",
                "revision": 2,
                "outcome": "once",
                "deadline": t + 120,
                "receipt": token,
            }));
        }
        // Polled approval uses /v4/actions/{id}/status + verify_action_status_receipt + /consume.
        let admission = p
            .consume(&db, &intent(), &action, &polled_approval())
            .await?;
        assert_eq!(admission.deadline, (t + 120) as i64);
        assert!(
            db.start_v4_install(&intent(), action.binding(), t as i64)
                .await?
        );
        assert!(
            !db.start_v4_install(&intent(), action.binding(), t as i64)
                .await?
        );
        let guard = p.fixture.lock();
        let worker = guard.as_ref().unwrap();
        assert_eq!(worker.statuses, 1);
        assert_eq!(worker.consumes, 1);
    }
    Ok(())
}

#[test]
fn cardea_v4_receipt_claims_are_closed() -> Result<()> {
    let provider = fixture();
    let p = provider.v4().unwrap();
    let a = sample_install_action(p);
    let t = 1_800_000_000u64;
    let (valid_jwt, receipt) = receipt_v5(&a, t, 41);
    let claims = serde_json::to_value(&receipt)?;

    let check_jwt = |jwt: String| {
        let status = ActionStatusResponse {
            phase: ActionPhase::Approved,
            revision: 2,
            outcome: Some(ActionOutcome::Once),
            deadline: Some((t + 120) as i64),
            lease_id: None,
            receipt: Some(jwt),
        };
        p.verify_status_receipt(&a, &request_id(), &status, t as i64)
            .is_ok()
    };

    assert!(check_jwt(valid_jwt));
    // Wrong key set, wrong typ, EdDSA, oversized (> 24,576 B) all rejected.
    assert!(!check_jwt(sign_hybrid(2, "cardea-receipt+jwt", &claims)));
    assert!(!check_jwt(sign_hybrid(4, "JWT", &claims)));
    assert!(!check_jwt(sign_eddsa(4, "cardea-receipt+jwt", &claims)));
    assert!(!check_jwt("a".repeat(Codec::ReceiptJwt.ceiling() + 1)));

    // Mutate every top-level claim and verify refusal.
    for key in [
        "iss",
        "sub",
        "aud",
        "version",
        "purpose",
        "request_id",
        "account_epoch",
        "environment",
        "action_digest",
        "ui_digest",
        "approved_digest",
        "presentation_mode",
        "decision",
        "uv_at",
        "jti",
        "iat",
        "exp",
        "operation",
    ] {
        let mut c = claims.clone();
        c[key] = match key {
            "version" => json!(4),
            "purpose" => json!("session.create"),
            "decision" => json!("deny"),
            "environment" => json!("development"),
            "request_id" => json!(B64.encode([7; 32])),
            "uv_at" => json!(t + 1),
            "exp" => json!(t - 1),
            "account_epoch" => json!(99),
            "iat" => json!(t + 60),
            "operation" => json!("agent.patch"),
            _ => json!("wrong"),
        };
        assert!(
            !check_jwt(sign_hybrid(4, "cardea-receipt+jwt", &c)),
            "{key}"
        );
    }

    // Mutate consumer and requester bindings.
    let mut bad_consumer = claims.clone();
    bad_consumer["consumer"]["id"] = json!(B64.encode([9; 16]));
    assert!(!check_jwt(sign_hybrid(
        4,
        "cardea-receipt+jwt",
        &bad_consumer
    )));
    let mut bad_requester = claims.clone();
    bad_requester["requester"]["key_generation"] = json!(99);
    assert!(!check_jwt(sign_hybrid(
        4,
        "cardea-receipt+jwt",
        &bad_requester
    )));

    // Extra field is rejected.
    let mut extra = claims.clone();
    extra["facts_digest"] = json!(a.binding());
    assert!(!check_jwt(sign_hybrid(4, "cardea-receipt+jwt", &extra)));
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
    let p = provider.v4().unwrap();
    let Sets::Hybrid(h) = &p.sets else {
        unreachable!()
    };
    let body = identity_claims("nonce", 100).to_string();
    let header = format!(
        r#"{{"alg":"{JOSE_ALG}","kid":"{}","typ":"id+jwt"}}"#,
        kid(2)
    );
    for jwt in [
        sign_raw_hybrid(2, &header, &body.replacen('{', r#"{"sub":"owner","#, 1)),
        sign_raw_hybrid(
            2,
            &header.replacen('{', r#"{"jku":"https://example.invalid","#, 1),
            &body,
        ),
        sign_raw_hybrid(2, &header.replacen('{', r#"{"kid":"dup","#, 1), &body),
    ] {
        assert!(
            cardea_oidc_client::v4::verify_v4_id_token(
                &jwt,
                &h.id_jwks,
                ISSUER,
                &principal(),
                "nonce",
                100
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn cardea_v4_introspection_rejects_unknown_fields_and_jkt_before_login_admission()
-> Result<()> {
    let provider = fixture();
    let db = store().await?;
    let p = provider.v4().unwrap();
    let tx = transaction(&provider).await?;
    let code = B64.encode([5; 32]);
    p.fixture.lock().as_mut().unwrap().introspection_extra = Some(json!("unrecognized"));
    assert!(p.exchange(&db, &tx, &code).await.is_err());
    p.fixture.lock().as_mut().unwrap().introspection_extra = None;
    p.fixture.lock().as_mut().unwrap().positional_cnf = true;
    assert!(p.exchange(&db, &tx, &code).await.is_err());
    p.fixture.lock().as_mut().unwrap().positional_cnf = false;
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
async fn cardea_v4_consume_retry_after_transport_failure_uses_reconcile_and_status() -> Result<()> {
    let provider = fixture();
    let p = provider.v4().unwrap();
    let db = store().await?;
    let action = sample_install_action(p);
    p.submit(&db, &intent(), &action).await?;
    let t = now_seconds()?;
    let (token1, _) = receipt_v5(&action, t, 70);
    // Hedged ML-DSA-65 produces a different signature string for the same receipt claims on re-poll.
    let (token2, _) = receipt_v5(&action, t, 71);
    assert_ne!(token1, token2);
    let approved = explicit_approval(token1.clone());
    {
        let mut guard = p.fixture.lock();
        let w = guard.as_mut().unwrap();
        w.deadline = (t + 120) as i64;
        w.status_reply = Some(approved_status(&token1, 2, t));
        w.lost = true;
        w.consumed_on_server = false;
    }
    assert!(p.consume(&db, &intent(), &action, &approved).await.is_err());

    let status = json!({
        "phase": "approved",
        "revision": 2,
        "outcome": "once",
        "deadline": t + 120,
        "receipt": token2,
    });
    for (field, wrong) in [
        ("revision", json!(1)),
        ("receipt", json!("changed")),
        ("phase", json!("pending")),
        ("extra", json!(null)),
        ("outcome", json!("lease")),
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
    assert_eq!(p.fixture.lock().as_ref().unwrap().reconciles, 6);
    assert_eq!(p.fixture.lock().as_ref().unwrap().statuses, 7);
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

#[tokio::test]
async fn cardea_v4_rotating_pins_require_live_disjoint_keys() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config");
    let mut c = config(dir.path());
    for (field, tag) in [("id_jwks", 12), ("access_jwks", 13), ("receipt_jwks", 14)] {
        c[field]["retiring"] = json!(HybridPublicJwk::new(&hybrid_pub(tag)));
    }
    write_json(&path, &c);
    let provider = OidcProvider::load(&path)?;
    let p = provider.v4().unwrap();
    let Sets::Hybrid(h) = &p.sets else {
        unreachable!()
    };
    *p.fixture.lock() = Some(Worker::default());
    assert!(p.check_sets().await.is_err());
    p.fixture.lock().as_mut().unwrap().rotating = true;
    p.check_sets().await?;
    for (set, tag) in [(&h.id_jwks, 2), (&h.access_jwks, 3), (&h.receipt_jwks, 4)] {
        for signer in [tag, tag + 10] {
            let jwt = sign_hybrid(signer, "id+jwt", &json!({}));
            assert!(verify_jws(&jwt, "id+jwt", set.keys()).is_ok());
        }
    }
    c["receipt_jwks"]["retiring"] = json!(HybridPublicJwk::new(&hybrid_pub(12)));
    write_json(&path, &c);
    assert!(OidcProvider::load(&path).is_err());
    Ok(())
}

#[tokio::test]
async fn cardea_v4_recovery_accepts_only_the_signed_deadline() -> Result<()> {
    for consumed_on_server in [true, false] {
        let provider = fixture();
        let p = provider.v4().unwrap();
        let db = store().await?;
        let action = sample_install_action(p);
        p.submit(&db, &intent(), &action).await?;
        let t = now_seconds()?;
        let (token, receipt) = receipt_v5(&action, t, 80);
        {
            let mut guard = p.fixture.lock();
            let w = guard.as_mut().unwrap();
            w.deadline = (t + 900) as i64;
            w.status_reply = Some(approved_status(&token, 2, t));
            w.lost = true;
            w.consumed_on_server = consumed_on_server;
        }
        assert!(
            p.consume(&db, &intent(), &action, &polled_approval())
                .await
                .is_err()
        );
        let saved = db.v4_intent(&intent()).await?;
        assert_eq!(saved.receipt_exp, Some(receipt.exp));
        p.fixture.lock().as_mut().unwrap().lost = false;
        // A later deadline than the one the owner signed is never installed.
        assert!(
            p.consume(&db, &intent(), &action, &polled_approval())
                .await
                .is_err()
        );
        assert!(db.v4_intent(&intent()).await?.deadline.is_none());
        {
            let mut guard = p.fixture.lock();
            let w = guard.as_mut().unwrap();
            w.deadline = receipt.exp;
            w.consumed_on_server = true;
        }
        let admission = p
            .consume(&db, &intent(), &action, &polled_approval())
            .await?;
        assert_eq!(admission.deadline, receipt.exp);
    }
    Ok(())
}

#[tokio::test]
async fn cardea_v4_supplied_revision_never_reaches_the_journal() -> Result<()> {
    let provider = fixture();
    let p = provider.v4().unwrap();
    let db = store().await?;
    let action = sample_install_action(p);
    p.submit(&db, &intent(), &action).await?;
    let t = now_seconds()?;
    let (token, _) = receipt_v5(&action, t, 81);
    {
        let mut guard = p.fixture.lock();
        let w = guard.as_mut().unwrap();
        w.deadline = (t + 120) as i64;
        w.status_reply = Some(json!({"phase": "pending", "revision": 0}));
    }
    let stale: Approval = serde_json::from_value(json!({
        "request_id": request_id(), "revision": 1, "receipt": token,
    }))?;
    assert!(p.awaiting_decision(&db, &intent(), &action, &stale).await?);
    assert!(p.consume(&db, &intent(), &action, &stale).await.is_err());
    assert!(db.v4_intent(&intent()).await?.receipt_jti.is_none());
    p.fixture.lock().as_mut().unwrap().status_reply = Some(approved_status(&token, 2, t));
    assert!(!p.awaiting_decision(&db, &intent(), &action, &stale).await?);
    p.consume(&db, &intent(), &action, &stale).await?;
    assert_eq!(db.v4_intent(&intent()).await?.expected_revision, Some(2));
    Ok(())
}

#[tokio::test]
async fn cardea_v4_an_unanswered_step_keeps_the_approval() -> Result<()> {
    for consumed_on_server in [false, true] {
        let provider = fixture();
        let p = provider.v4().unwrap();
        let db = store().await?;
        let action = sample_install_action(p);
        p.submit(&db, &intent(), &action).await?;
        let t = now_seconds()?;
        let (token, receipt) = receipt_v5(&action, t, 81);
        let set = |change: &dyn Fn(&mut Worker)| change(p.fixture.lock().as_mut().unwrap());
        let approval = polled_approval();
        set(&|w| {
            w.deadline = receipt.exp;
            w.status_reply = Some(json!({"phase": "pending", "revision": 0}));
            w.unreachable = true;
        });
        assert!(p.admit(&db, &intent(), &action, &approval).await?.is_none());
        set(&|w| w.unreachable = false);
        assert!(p.admit(&db, &intent(), &action, &approval).await?.is_none());
        // The owner approves, and the reply to the consume is lost.
        set(&|w| {
            w.status_reply = Some(approved_status(&token, 2, t));
            w.lost = true;
            w.consumed_on_server = consumed_on_server;
        });
        assert!(p.admit(&db, &intent(), &action, &approval).await?.is_none());
        assert!(db.v4_intent(&intent()).await?.receipt_jti.is_some());
        set(&|w| w.lost = false);
        let admission = p.admit(&db, &intent(), &action, &approval).await?;
        assert_eq!(admission.map(|a| a.deadline), Some(receipt.exp));
    }
    Ok(())
}
