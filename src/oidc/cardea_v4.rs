//! Host-only Principal X (Cardea v4 Phase 2 Hybrid PQC `cardea-mldsa65-ed25519-v1`).
//! No discovery, redirects or legacy client authentication.
use super::*;
use crate::store::Store;
use anyhow::ensure;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use cardea_core::kernel_v4::{
    app_call::Target,
    audience::ReviewEnvironment,
    hybrid::{
        JOSE_ALG, PublicJwk as HybridPublicJwk, SEED_LEN, SigningKey as HybridSigningKey,
        SigningSet, components_disjoint,
    },
};
use cardea_oidc_client::actions::{ActionHttpError, classify_http_error};
use cardea_oidc_client::v4::{
    HybridJwksSet, PrincipalBinding, sign_cardea_assertion, validate_v4_jwks_url,
};
use rand::RngCore as _;
use serde_json::{Value, json};
use zeroize::Zeroizing;
mod login;
mod review;
pub use review::{
    Action, Admission, Approval, DeployConsumption, OP_DEPLOY_ACTIVATE, ReceiptPins,
    sha256_digest_b64url,
};
#[cfg(test)]
mod tests;

const ORIGIN: &str = "https://cardea.stormbird.xyz";
pub const ISSUER: &str = "https://cardea.stormbird.xyz/oauth2/v4";
pub const RECEIPT_CLOCK_SKEW_SECS: i64 = 5;
const PREFIX: &str = "urn:ietf:params:oauth:request_uri:";
const INVALID: &str = "invalid Cardea v4 evidence";

/// Cardea gave no answer, which is never a decision: the same step may be
/// asked again.
#[derive(Debug)]
struct Unavailable;
impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cardea unavailable")
    }
}

/// The protocol crates return plain codes, so keep the code as the cause.
fn invalid(cause: impl std::fmt::Debug) -> anyhow::Error {
    anyhow::anyhow!("{cause:?}").context(INVALID)
}
pub const HYBRID_ALG: &str = JOSE_ALG;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    protocol: String,
    origin: String,
    issuer: String,
    client_id: String,
    kid: String,
    public_key: String,
    client_private_key_file: PathBuf,
    account_epoch: u64,
    key_generation: u64,
    capability_generation: u64,
    redirect_uri: String,
    subject: String,
    account: String,
    #[serde(default)]
    admin_account: Option<String>,
    identity_audience: String,
    action_audience: String,
    #[serde(default)]
    environment: Option<String>,
    id_jwks: Pin,
    access_jwks: Pin,
    receipt_jwks: Pin,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    uri: String,
    kid: String,
    alg: String,
    #[serde(rename = "pub")]
    public: String,
    #[serde(default)]
    kty: Option<String>,
    #[serde(default, rename = "use")]
    use_: Option<String>,
    retiring: Option<HybridPublicJwk>,
}

impl Pin {
    fn parse(&self, set: SigningSet) -> Result<HybridJwksSet> {
        validate_v4_jwks_url(&self.uri, ORIGIN, set).map_err(invalid)?;
        ensure!(
            self.alg == JOSE_ALG
                && self.kty.as_deref().unwrap_or("AKP") == "AKP"
                && self.use_.as_deref().unwrap_or("sig") == "sig",
            INVALID
        );
        let jwk = HybridPublicJwk {
            kty: "AKP".into(),
            alg: self.alg.clone(),
            public: self.public.clone(),
            kid: self.kid.clone(),
            use_: "sig".into(),
        };
        // Avoid passing expanded ML-DSA keys through nested iterator adapters.
        let mut keys = Vec::with_capacity(2);
        for pinned in std::iter::once(&jwk).chain(self.retiring.iter()) {
            keys.push(pinned.key().map_err(invalid)?);
        }
        HybridJwksSet::from_keys(set, keys).map_err(invalid)
    }
}

pub struct Profile {
    config: Config,
    environment: ReviewEnvironment,
    key: HybridSigningKey,
    id_jwks: HybridJwksSet,
    access_jwks: HybridJwksSet,
    receipt_jwks: HybridJwksSet,
    http: reqwest::Client,
    // Bounded request URI replay cache. Durable login admission remains authoritative.
    pushed: parking_lot::Mutex<HashMap<String, Instant>>,
    #[cfg(test)]
    fixture: parking_lot::Mutex<Option<tests::Worker>>,
}

impl Profile {
    /// Public key bytes for the Principal and every active or retiring pinned
    /// JWKS key (ID, access, and receipt), for cross-role disjointness checks.
    pub fn all_public_key_bytes(&self) -> Vec<&[u8]> {
        let mut keys = Vec::with_capacity(7);
        keys.push(self.key.public_key().as_slice());
        for set in [&self.id_jwks, &self.access_jwks, &self.receipt_jwks] {
            for key in set.keys() {
                keys.push(key.as_bytes());
            }
        }
        keys
    }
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

fn decode<T: serde::de::DeserializeOwned>(b: &[u8]) -> Result<T> {
    crate::credentials::decode_private_json(b, INVALID)
}

fn decode_hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => anyhow::bail!(INVALID),
    }
}

fn load_hybrid_seed(path: &Path) -> Result<HybridSigningKey> {
    let raw_bytes = Zeroizing::new(read_protected_file(path)?);
    let mut seed = Zeroizing::new([0u8; SEED_LEN]);
    if raw_bytes.len() == SEED_LEN {
        seed.copy_from_slice(&raw_bytes);
    } else {
        let text = std::str::from_utf8(&raw_bytes).map_err(invalid)?;
        let trimmed = text.trim();
        if trimmed.len() == SEED_LEN * 2 {
            for (dst, chunk) in seed.iter_mut().zip(trimmed.as_bytes().as_chunks::<2>().0) {
                *dst = (decode_hex_nibble(chunk[0])? << 4) | decode_hex_nibble(chunk[1])?;
            }
        } else if trimmed.len() == (SEED_LEN * 8).div_ceil(6) {
            // The decoder's error quotes a character of the key; keep only its kind.
            B64.decode_slice(trimmed, &mut seed[..])
                .map_err(|cause| invalid(std::mem::discriminant(&cause)))?;
        } else {
            anyhow::bail!(INVALID);
        }
    }
    ensure!(seed[..32] != seed[32..], INVALID);
    Ok(HybridSigningKey::from_seed(&seed))
}

fn valid_v4_audience(aud: &str) -> bool {
    Target::new(aud, "/ok").is_ok()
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
    raw::<32>(&c.kid)?;
    ensure!(
        c.protocol == "v4"
            && c.origin == ORIGIN
            && c.issuer == ISSUER
            && valid_subject(&c.subject)
            && valid_v4_audience(&c.identity_audience)
            && valid_v4_audience(&c.action_audience)
            && [c.account_epoch, c.key_generation, c.capability_generation]
                .iter()
                .all(|g| *g > 0 && *g <= 9_007_199_254_740_991)
            && c.client_private_key_file.is_absolute(),
        INVALID
    );
    let environment = ReviewEnvironment::derive(&c.action_audience);
    if let Some(configured_env) = &c.environment {
        ensure!(configured_env == environment.as_str(), INVALID);
    }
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
    let key = load_hybrid_seed(&c.client_private_key_file)?;
    ensure!(
        key.key_id() == c.kid && B64.encode(key.public_key()) == c.public_key,
        INVALID
    );
    let id_jwks = c.id_jwks.parse(SigningSet::Id)?;
    let access_jwks = c.access_jwks.parse(SigningSet::Access)?;
    let receipt_jwks = c.receipt_jwks.parse(SigningSet::Receipt)?;
    let mut kids = BTreeSet::from([c.kid.clone()]);
    let mut components = vec![key.public_key().as_slice()];
    for set in [&id_jwks, &access_jwks, &receipt_jwks] {
        for key in set.keys() {
            ensure!(kids.insert(key.key_id()), INVALID);
            components.push(key.as_bytes());
        }
    }
    ensure!(components_disjoint(components), INVALID);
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
                environment,
                key,
                id_jwks,
                access_jwks,
                receipt_jwks,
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

impl Profile {
    pub fn registration(&self) -> Value {
        let c = &self.config;
        json!({
            "protocol": "v4",
            "alg": JOSE_ALG,
            "principal": c.client_id,
            "kid": c.kid,
            "public_key": c.public_key,
            "epoch": c.account_epoch,
            "key": c.key_generation,
            "capability": c.capability_generation,
            "identity": c.identity_audience,
            "action": c.action_audience,
            "environment": self.environment.as_str(),
            "subject": c.subject,
            "callback": c.redirect_uri,
        })
    }

    pub fn callback(&self) -> &str {
        &self.config.redirect_uri
    }

    pub fn subject(&self) -> &str {
        &self.config.subject
    }

    // Check all active and retiring hybrid AKP keys for ambiguity, even when only one set signs.
    async fn check_sets(&self) -> Result<()> {
        let c = &self.config;
        let mut kids = BTreeSet::from([c.kid.clone()]);
        let mut all_keys = vec![self.key.public_key().to_vec()];
        for (pin, pinned, set) in [
            (&c.id_jwks, &self.id_jwks, SigningSet::Id),
            (&c.access_jwks, &self.access_jwks, SigningSet::Access),
            (&c.receipt_jwks, &self.receipt_jwks, SigningSet::Receipt),
        ] {
            let bytes = self.send_raw(self.http.get(&pin.uri)).await?;
            let text = std::str::from_utf8(&bytes).map_err(invalid)?;
            let parsed = HybridJwksSet::parse(text, set).map_err(invalid)?;
            ensure!(
                pinned.keys().iter().all(|expected| parsed
                    .keys()
                    .iter()
                    .any(|live| live.as_bytes() == expected.as_bytes())),
                INVALID
            );
            for key in parsed.keys() {
                ensure!(kids.insert(key.key_id()), INVALID);
                all_keys.push(key.as_bytes().to_vec());
            }
        }
        ensure!(
            components_disjoint(all_keys.iter().map(Vec::as_slice)),
            INVALID
        );
        Ok(())
    }

    async fn send_raw(&self, request: reqwest::RequestBuilder) -> Result<Vec<u8>> {
        #[cfg(test)]
        if let Some(worker) = self.fixture.lock().as_mut() {
            return worker.respond(request.build()?);
        }
        let res = request.send().await.context(Unavailable)?;
        let status = res.status();
        if status.is_server_error() {
            return Err(anyhow::anyhow!("HTTP {}", status.as_u16()).context(Unavailable));
        }
        if status == reqwest::StatusCode::GONE {
            return Err(invalid(status).context(cardea_authorization::Error::Expired));
        }
        if status == reqwest::StatusCode::CONFLICT {
            let body = read_bounded_bytes(res, 1024, "Cardea").await?;
            let refusal = classify_http_error(status.as_u16(), &body);
            // Only a definite decision can be reported to the deployment gate as replay.
            let conflict = matches!(
                refusal,
                ActionHttpError::Consumed | ActionHttpError::IdempotencyConflict
            ) || matches!(&refusal, ActionHttpError::Conflict(Some(code)) if code == "conflict");
            return Err(if refusal.is_retryable() {
                anyhow::anyhow!("busy").context(Unavailable)
            } else if conflict {
                invalid(refusal).context(cardea_authorization::Error::Conflict)
            } else {
                invalid(refusal)
            });
        }
        ensure!(
            res.status().is_success()
                && res
                    .headers()
                    .get(CONTENT_TYPE)
                    .and_then(|s| s.to_str().ok())
                    .is_some_and(|s| s.split(';').next() == Some("application/json")),
            INVALID
        );
        match read_bounded_bytes(res, MAX_TOKEN_RESPONSE_BYTES, "Cardea").await {
            Err(cut) if cut.is::<reqwest::Error>() => Err(cut.context(Unavailable)),
            read => read,
        }
    }

    async fn send<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T> {
        decode(&self.send_raw(request).await?)
    }

    fn assertion(&self, url: &str, bytes: &[u8], iat: i64, jti: [u8; 16]) -> Result<String> {
        let c = &self.config;
        let mut rnd = [0u8; 32];
        rand::rngs::OsRng.try_fill_bytes(&mut rnd)?;
        sign_cardea_assertion(
            &self.key,
            Some(PrincipalBinding {
                principal_id: &c.client_id,
                key_generation: c.key_generation,
                capability_generation: c.capability_generation,
                account_epoch: c.account_epoch,
            }),
            "POST",
            url,
            bytes,
            jti,
            iat,
            &rnd,
        )
        .map_err(invalid)
    }

    async fn post_raw(&self, store: &Store, path: &str, body: Vec<u8>) -> Result<Vec<u8>> {
        let url = format!("{ORIGIN}{path}");
        let now = i64::try_from(now_seconds()?)?;
        let jti_bytes = random_jti()?;
        let jti = B64.encode(jti_bytes);
        store
            .admit_v4_proof(&url, &self.config.client_id, &jti, now, now + 60, now)
            .await?;
        let proof = self.assertion(&url, &body, now, jti_bytes)?;
        let mut header = reqwest::header::HeaderValue::from_str(&proof)?;
        header.set_sensitive(true);
        // A fixture may route the signed production URL to a loopback listener.
        #[cfg(feature = "test-support")]
        let url = format!("{}{path}", self.config.origin);
        self.send_raw(
            self.http
                .post(url)
                .header(CONTENT_TYPE, "application/json")
                .header("Cardea-Assertion", header)
                .body(body),
        )
        .await
    }

    async fn post<T: serde::de::DeserializeOwned>(
        &self,
        store: &Store,
        path: &str,
        data: Value,
    ) -> Result<T> {
        decode(
            &self
                .post_raw(store, path, serde_json::to_vec(&data)?)
                .await?,
        )
    }
}

fn random_jti() -> Result<[u8; 16]> {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.try_fill_bytes(&mut bytes)?;
    Ok(bytes)
}

#[cfg(feature = "test-support")]
pub fn cardea_v4_provider(root: &std::path::Path) -> std::sync::Arc<OidcProvider> {
    use std::os::unix::fs::PermissionsExt;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let issuer = crate::oidc::cardea_v4::ISSUER;
    let seed = |tag: u8| {
        let mut bytes = [0u8; SEED_LEN];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = tag.wrapping_mul(37).wrapping_add(i as u8);
        }
        bytes
    };
    let signing = |tag: u8| HybridSigningKey::from_seed(&seed(tag));
    let pin = |tag: u8, suffix: &str| {
        let sk = signing(tag);
        json!({
            "uri": format!("{issuer}/jwks{suffix}"),
            "kid": sk.key_id(),
            "alg": JOSE_ALG,
            "pub": B64.encode(sk.public_key()),
        })
    };
    let principal_seed = seed(1);
    let principal_sk = HybridSigningKey::from_seed(&principal_seed);
    let key = root.join("key");
    let config = root.join("config");
    std::fs::write(&key, B64.encode(principal_seed)).unwrap();
    std::fs::write(
        &config,
        json!({
            "protocol": "v4",
            "origin": ORIGIN,
            "issuer": issuer,
            "client_id": B64.encode([1u8; 16]),
            "kid": principal_sk.key_id(),
            "public_key": B64.encode(principal_sk.public_key()),
            "client_private_key_file": key,
            "account_epoch": 1,
            "key_generation": 1,
            "capability_generation": 2,
            "redirect_uri": "https://matrix.stormbird.xyz/api/auth/providers/cardea/callback",
            "subject": "owner",
            "account": "operator",
            "identity_audience": "https://matrix.stormbird.xyz",
            "action_audience": "https://matrix.stormbird.xyz",
            "id_jwks": pin(2, ""),
            "access_jwks": pin(3, "/at"),
            "receipt_jwks": pin(4, "/receipt"),
        })
        .to_string(),
    )
    .unwrap();
    for path in [&key, &config] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::sync::Arc::new(OidcProvider::load(&config).unwrap())
}

#[cfg(feature = "test-support")]
pub fn cardea_v4_loopback_provider(root: &Path, port: u16) -> std::sync::Arc<OidcProvider> {
    use std::sync::Arc;
    let mut provider = cardea_v4_provider(root);
    let RuntimeClientAuthentication::CardeaV4(profile) =
        &mut Arc::get_mut(&mut provider).unwrap().client_authentication
    else {
        unreachable!()
    };
    Arc::get_mut(profile).unwrap().config.origin = format!("http://127.0.0.1:{port}");
    provider
}
