//! Host-only Principal X. No discovery, redirects or legacy client authentication.
use super::*;
use crate::store::Store;
use anyhow::ensure;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use rand::RngCore as _;
use serde_json::{Value, json};
mod login;
mod review;
pub use review::{Action, Admission, Approval};
#[cfg(test)]
mod tests;

const ORIGIN: &str = "https://cardea.stormbird.xyz";
pub const ISSUER: &str = "https://cardea.stormbird.xyz/oauth2/v4";
pub const RECEIPT_CLOCK_SKEW_SECS: i64 = 5;
const PREFIX: &str = "urn:ietf:params:oauth:request_uri:";
const INVALID: &str = "invalid Cardea v4 evidence";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    protocol: String,
    origin: String,
    issuer: String,
    client_id: String,
    kid: String,
    client_private_key_file: PathBuf,
    account_epoch: u64,
    key_generation: u64,
    capability_generation: u64,
    redirect_uri: String,
    subject: String,
    account: String,
    admin_account: Option<String>,
    identity_audience: String,
    action_audience: String,
    environment: String,
    id_jwks: Pin,
    access_jwks: Pin,
    receipt_jwks: Pin,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    uri: String,
    kid: String,
    x: String,
}

pub struct Profile {
    config: Config,
    key: SigningKey,
    thumbprint: String,
    http: reqwest::Client,
    // Bounded request URI replay cache. Durable login admission remains authoritative.
    pushed: parking_lot::Mutex<HashMap<String, Instant>>,
    #[cfg(test)]
    fixture: parking_lot::Mutex<Option<tests::Worker>>,
}

impl OidcProvider {
    pub fn v4(&self) -> Option<&Profile> {
        if let RuntimeClientAuthentication::CardeaV4(p) = &self.client_authentication {
            Some(p)
        } else {
            None
        }
    }
}

pub(super) fn reject_v4_endpoints<'a>(urls: impl IntoIterator<Item = &'a str>) -> Result<()> {
    for raw in urls {
        let url = Url::parse(raw)?;
        let path = url.path();
        ensure!(
            url.host_str() != Some("cardea.stormbird.xyz") || !path.contains('%'),
            INVALID
        );
        ensure!(
            !path.split('/').any(|part| part.eq_ignore_ascii_case("v4"))
                || (url.host_str() != Some("cardea.stormbird.xyz")
                    && !path.starts_with("/oauth2/v4")),
            "v4 endpoint in legacy configuration"
        );
    }
    Ok(())
}

fn raw<const N: usize>(s: &str) -> Result<[u8; N]> {
    ensure!(s.len() == (8 * N).div_ceil(6), INVALID);
    B64.decode(s)?.try_into().map_err(|decoded: Vec<u8>| {
        anyhow::anyhow!("invalid Cardea field length {}", decoded.len())
    })
}
fn digest(data: &[u8]) -> String {
    B64.encode(Sha256::digest(data))
}
fn decode<T: serde::de::DeserializeOwned>(b: &[u8]) -> Result<T> {
    crate::credentials::decode_private_json(b, INVALID)
}
fn public(s: &str) -> Result<VerifyingKey> {
    validate_ed25519_public_key(&raw(s)?)
}

/// Decode a pinned Ed25519 key and reject small-order points.
pub fn validate_ed25519_public_key(bytes: &[u8; 32]) -> Result<VerifyingKey> {
    let k = VerifyingKey::from_bytes(bytes)?;
    ensure!(!k.is_weak(), INVALID);
    Ok(k)
}

/// Verify the original compact JWS signing input under an Ed25519 pin.
/// Callers separately enforce their closed header and claims profiles.
pub fn verify_strict_ed25519_jws(
    public_key: &[u8; 32],
    signing_input: &[u8],
    signature_b64: &str,
) -> Result<()> {
    let key = validate_ed25519_public_key(public_key)?;
    key.verify_strict(signing_input, &Signature::from_bytes(&raw(signature_b64)?))?;
    Ok(())
}

pub(super) fn load(bytes: &[u8]) -> Result<OidcProvider> {
    let c: Config = decode(bytes)?;
    raw::<16>(&c.client_id)?;
    ensure!(
        c.protocol == "v4"
            && c.origin == ORIGIN
            && c.issuer == ISSUER
            && valid_identifier(&c.kid)
            && valid_subject(&c.subject)
            && valid_identifier(&c.identity_audience)
            && valid_identifier(&c.action_audience)
            && matches!(
                c.environment.as_str(),
                "production" | "staging" | "development" | "test"
            )
            && [c.account_epoch, c.key_generation, c.capability_generation]
                .iter()
                .all(|g| *g > 0 && *g <= 9_007_199_254_740_991)
            && c.client_private_key_file.is_absolute(),
        INVALID
    );
    let redirect = exact_https_url(&c.redirect_uri)?;
    ensure!(
        !c.redirect_uri.contains('*')
            && c.redirect_uri
                == format!(
                    "{}/api/auth/providers/cardea/callback",
                    redirect.origin().ascii_serialization()
                ),
        INVALID
    );
    let account = crate::credentials::normalize_username(&c.account)?;
    ensure!(account == c.account, INVALID);
    let admin_account = c
        .admin_account
        .as_deref()
        .map(crate::credentials::normalize_username)
        .transpose()?;
    let jwk: PrivateJwk = decode(&read_protected_file(&c.client_private_key_file)?)?;
    let key = SigningKey::from_bytes(&raw(&jwk.d)?);
    ensure!(c.kid == digest(key.verifying_key().as_bytes()), INVALID);
    ensure!(
        jwk.kty == "OKP" && jwk.crv == "Ed25519" && key.verifying_key() == public(&jwk.x)?,
        INVALID
    );
    let mut kids = BTreeSet::from([&c.kid]);
    let mut keys = BTreeSet::from([&jwk.x]);
    for (pin, suffix) in [
        (&c.id_jwks, ""),
        (&c.access_jwks, "/at"),
        (&c.receipt_jwks, "/receipt"),
    ] {
        ensure!(
            pin.uri == format!("{ISSUER}/jwks{suffix}")
                && valid_identifier(&pin.kid)
                && kids.insert(&pin.kid)
                && keys.insert(&pin.x),
            INVALID
        );
        public(&pin.x)?;
    }
    let thumbprint =
        digest(format!(r#"{{"crv":"Ed25519","kty":"OKP","x":"{}"}}"#, jwk.x).as_bytes());
    let http = build_oidc_http_client()?;
    Ok(OidcProvider {
        id: "cardea".into(),
        display_name: "Cardea".into(),
        button_label: "Continue with Cardea".into(),
        issuer: c.issuer.clone(),
        authorization_endpoint: Url::parse(&format!("{ISSUER}/authorize"))?,
        pushed_authorization_request_endpoint: Some(format!("{ISSUER}/par")),
        token_endpoint: format!("{ISSUER}/token"),
        end_session_endpoint: None,
        post_logout_redirect_uri: None,
        scopes: "openid".into(),
        authorization_parameters: BTreeMap::new(),
        client_id: c.client_id.clone(),
        account,
        admin_account,
        subject: c.subject.clone(),
        redirect_uri: c.redirect_uri.clone(),
        jwks_uri: None,
        id_token_verifier: IdTokenVerifier::Jwks {
            allowed_algorithms: vec![],
        },
        client_authentication: RuntimeClientAuthentication::CardeaV4(std::sync::Arc::new(
            Profile {
                config: c,
                key,
                thumbprint,
                http: http.clone(),
                pushed: Default::default(),
                #[cfg(test)]
                fixture: Default::default(),
            },
        )),
        http,
    })
}

pub(super) fn par_id(location: &str) -> Result<String> {
    let url = Url::parse(location)?;
    let uri = url
        .query_pairs()
        .find(|(k, _)| k == "request_uri")
        .context(INVALID)?
        .1;
    let id = uri.strip_prefix(PREFIX).context(INVALID)?;
    raw::<32>(id)?;
    Ok(id.into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    alg: String,
    typ: String,
    kid: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    keys: Vec<Jwk>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Jwk {
    alg: String,
    kid: String,
    kty: String,
    crv: String,
    r#use: String,
    x: String,
}

fn verify<T: serde::de::DeserializeOwned>(pin: &Pin, typ: &str, token: &str) -> Result<T> {
    ensure!(token.len() <= MAX_JWT_BYTES, INVALID);
    let (input, sig) = token.rsplit_once('.').context(INVALID)?;
    let (header, payload) = input.split_once('.').context(INVALID)?;
    let h: Header = decode(&B64.decode(header)?)?;
    ensure!(
        h.alg == "EdDSA" && h.typ == typ && h.kid == pin.kid,
        INVALID
    );
    verify_strict_ed25519_jws(&raw(&pin.x)?, input.as_bytes(), sig)?;
    decode(&B64.decode(payload)?)
}

impl Profile {
    pub fn registration(&self) -> Value {
        let c = &self.config;
        json!({"protocol":"v4","principal":c.client_id,"kid":c.kid,"jkt":self.thumbprint,"epoch":c.account_epoch,"key":c.key_generation,"capability":c.capability_generation,"identity":c.identity_audience,"action":c.action_audience,"environment":c.environment,"subject":c.subject,"callback":c.redirect_uri})
    }
    pub fn callback(&self) -> &str {
        &self.config.redirect_uri
    }
    pub fn subject(&self) -> &str {
        &self.config.subject
    }

    // Check all active and retiring keys for ambiguity, even when only one set signs.
    async fn check_sets(&self) -> Result<()> {
        let c = &self.config;
        let mut ids = BTreeSet::from([c.kid.clone()]);
        let mut keys = BTreeSet::from([B64.encode(self.key.verifying_key().as_bytes())]);
        for pin in [&c.id_jwks, &c.access_jwks, &c.receipt_jwks] {
            let set: Set = self.send(self.http.get(&pin.uri)).await?;
            ensure!(
                (1..=2).contains(&set.keys.len())
                    && set.keys.iter().any(|k| k.kid == pin.kid && k.x == pin.x),
                INVALID
            );
            for key in set.keys {
                public(&key.x)?;
                ensure!(
                    key.kty == "OKP"
                        && key.crv == "Ed25519"
                        && key.r#use == "sig"
                        && key.alg == "EdDSA"
                        && valid_identifier(&key.kid)
                        && ids.insert(key.kid)
                        && keys.insert(key.x),
                    INVALID
                );
            }
        }
        Ok(())
    }

    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T> {
        #[cfg(test)]
        if let Some(worker) = self.fixture.lock().as_mut() {
            return decode(&worker.respond(request.build()?)?);
        }
        let res = request.send().await.context("Cardea unavailable")?;
        ensure!(
            res.status().is_success()
                && res
                    .headers()
                    .get(CONTENT_TYPE)
                    .and_then(|s| s.to_str().ok())
                    .is_some_and(|s| s.split(';').next() == Some("application/json")),
            INVALID
        );
        decode(&read_bounded_bytes(res, MAX_TOKEN_RESPONSE_BYTES, "Cardea").await?)
    }

    fn assertion(&self, url: &str, bytes: &[u8], iat: u64, jti: &str) -> Result<String> {
        let c = &self.config;
        let h = json!({"alg":"EdDSA","typ":"cardea-assertion+jwt","kid":c.kid});
        let b = json!({"iss":c.client_id,"sub":c.client_id,"aud":url,"htu":url,"htm":"POST","body_digest":digest(bytes),
            "iat":iat,"exp":iat+60,"jti":jti,"account_epoch":c.account_epoch,"key_generation":c.key_generation,"capability_generation":c.capability_generation});
        let input = format!(
            "{}.{}",
            B64.encode(serde_json::to_vec(&h)?),
            B64.encode(serde_json::to_vec(&b)?)
        );
        Ok(format!(
            "{input}.{}",
            B64.encode(self.key.sign(input.as_bytes()).to_bytes())
        ))
    }

    async fn post<T: serde::de::DeserializeOwned>(
        &self,
        store: &Store,
        path: &str,
        data: Value,
    ) -> Result<T> {
        let body = serde_json::to_vec(&data)?;
        let url = format!("{ORIGIN}{path}");
        let now = i64::try_from(now_seconds()?)?;
        let jti = random_id()?;
        store
            .admit_v4_proof(&url, &self.config.client_id, &jti, now, now + 60, now)
            .await?;
        let proof = self.assertion(&url, &body, now as u64, &jti)?;
        let mut header = reqwest::header::HeaderValue::from_str(&proof)?;
        header.set_sensitive(true);
        self.send(
            self.http
                .post(url)
                .header(CONTENT_TYPE, "application/json")
                .header("Cardea-Assertion", header)
                .body(body),
        )
        .await
    }
}

fn random_id() -> Result<String> {
    let mut bytes = [0; 16];
    rand::rngs::OsRng.try_fill_bytes(&mut bytes)?;
    Ok(B64.encode(bytes))
}

#[cfg(feature = "test-support")]
pub fn cardea_v4_provider(root: &std::path::Path) -> std::sync::Arc<OidcProvider> {
    use std::os::unix::fs::PermissionsExt;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let issuer = crate::oidc::cardea_v4::ISSUER;
    let public = |n| {
        B64.encode(
            ed25519_dalek::SigningKey::from_bytes(&[n; 32])
                .verifying_key()
                .as_bytes(),
        )
    };
    let pin = |n, suffix: &str| json!({"uri":format!("{issuer}/jwks{suffix}"),"kid":format!("key-{n}"),"x":public(n)});
    let key = root.join("key");
    let config = root.join("config");
    std::fs::write(
        &key,
        json!({"kty":"OKP","crv":"Ed25519","x":public(1),"d":B64.encode([1;32])}).to_string(),
    )
    .unwrap();
    std::fs::write(&config,json!({"protocol":"v4","origin":"https://cardea.stormbird.xyz","issuer":issuer,
        "client_id":B64.encode([1;16]),"kid":B64.encode(Sha256::digest(B64.decode(public(1)).unwrap())),"client_private_key_file":key,"account_epoch":1,
        "key_generation":1,"capability_generation":1,"redirect_uri":"https://matrix.stormbird.xyz/api/auth/providers/cardea/callback",
        "subject":"owner","account":"operator","environment":"test","identity_audience":"app.test","action_audience":"app.test",
        "id_jwks":pin(2,""),"access_jwks":pin(3,"/at"),"receipt_jwks":pin(4,"/receipt")}).to_string()).unwrap();
    for path in [&key, &config] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::sync::Arc::new(OidcProvider::load(&config).unwrap())
}
