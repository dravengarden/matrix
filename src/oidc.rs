//! Cardea OIDC Authorization Code + PKCE consumer profile.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read as _;
use std::net::IpAddr;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use base64::Engine as _;
use cowboy_plugin_sdk::{
    AuthenticationProtocol, AuthenticationProviderContract, OidcClientAuthenticationMethod,
    OidcIdTokenAlgorithm,
};
use ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier as _, VerifyingKey};
use p256::ecdsa::{Signature as P256Signature, SigningKey as P256SigningKey};
use p256::pkcs8::DecodePrivateKey as _;
use reqwest::header::CONTENT_TYPE;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::credentials::new_session_token;
use crate::digest::hex_sha256;

pub mod cardea_v4;
#[path = "oidc_consumer_passkey.rs"]
mod consumer_passkey;
mod legacy;
use cardea_v4::reject_v4_endpoints;
pub use consumer_passkey::*;

#[path = "oidc_handoffs.rs"]
mod handoffs;
pub use handoffs::*;

pub const TRANSACTION_COOKIE: &str = "cowboy_oidc";
const CONFIG_SCHEMA: &str = "dravengarden.cowboy.cardea-oidc/v1";
const TRANSACTION_TTL: Duration = Duration::from_secs(5 * 60);
const MAX_TRANSACTIONS: usize = 256;
const MAX_TRANSACTIONS_PER_IP: usize = 8;
const NATIVE_HANDOFF_TTL: Duration = Duration::from_secs(60);
const MAX_NATIVE_HANDOFFS: usize = 128;
const MAX_SECRET_BYTES: u64 = 32_768;
const MAX_TOKEN_RESPONSE_BYTES: usize = 32 * 1_024;
const MAX_PAR_RESPONSE_BYTES: usize = 8 * 1_024;
const MAX_JWKS_RESPONSE_BYTES: usize = 64 * 1_024;
const MAX_JWT_BYTES: usize = 8_192;
const BACKCHANNEL_REVOCATION_TTL: Duration = Duration::from_secs(3_600);
const MAX_BACKCHANNEL_REVOCATIONS: usize = 512;
const MAX_AUTHENTICATION_METHODS: usize = 16;
const MAX_AUTHENTICATION_METHOD_BYTES: usize = 64;
const MAX_AUTHENTICATION_CONTEXT_BYTES: usize = 256;
const CLIENT_ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcProviderRuntimeDocument {
    pub client_id: String,
    pub redirect_uri: String,
    pub subject: String,
    pub account: String,
    #[serde(default)]
    pub admin_account: Option<String>,
    #[serde(default)]
    pub post_logout_redirect_uri: Option<String>,
    pub client_authentication: OidcRuntimeClientAuthentication,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum OidcRuntimeClientAuthentication {
    ClientSecretPost {
        client_secret_file: PathBuf,
    },
    PrivateKeyJwtEd25519 {
        key_id: String,
        private_key_file: PathBuf,
    },
    AppleClientSecretEs256 {
        team_id: String,
        key_id: String,
        private_key_file: PathBuf,
    },
}

#[derive(Default, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LegacyProtocol {
    #[default]
    Legacy,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderDocument {
    #[serde(default, rename = "protocol")]
    _protocol: LegacyProtocol,
    schema: String,
    display_name: String,
    issuer: String,
    client_id: String,
    client_key_id: String,
    client_private_key_file: PathBuf,
    id_token_key_id: String,
    id_token_public_key_jwk: PublicJwk,
    subject: String,
    account: String,
    #[serde(default)]
    admin_account: Option<String>,
    redirect_uri: String,
    #[serde(default)]
    end_session_endpoint: Option<String>,
    #[serde(default)]
    post_logout_redirect_uri: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PrivateJwk {
    crv: String,
    d: String,
    kty: String,
    x: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicJwk {
    crv: String,
    kty: String,
    x: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PushedAuthorizationResponse {
    request_uri: String,
    expires_in: u64,
}

#[derive(Clone)]
pub struct OidcProvider {
    id: String,
    display_name: String,
    button_label: String,
    issuer: String,
    authorization_endpoint: Url,
    pushed_authorization_request_endpoint: Option<String>,
    token_endpoint: String,
    jwks_uri: Option<String>,
    end_session_endpoint: Option<Url>,
    post_logout_redirect_uri: Option<Url>,
    scopes: String,
    authorization_parameters: BTreeMap<String, String>,
    client_id: String,
    client_authentication: RuntimeClientAuthentication,
    id_token_verifier: IdTokenVerifier,
    subject: String,
    account: String,
    admin_account: Option<String>,
    redirect_uri: String,
    http: reqwest::Client,
}

#[derive(Clone)]
enum RuntimeClientAuthentication {
    CardeaV4(std::sync::Arc<cardea_v4::Profile>),
    ClientSecretPost(String),
    PrivateKeyJwtEd25519 {
        key_id: String,
        signing_seed: [u8; 32],
    },
    AppleClientSecretEs256 {
        team_id: String,
        key_id: String,
        signing_key: P256SigningKey,
    },
}

#[derive(Clone)]
enum IdTokenVerifier {
    PinnedEd25519 {
        key_id: String,
        verifying_key: [u8; 32],
    },
    Jwks {
        allowed_algorithms: Vec<OidcIdTokenAlgorithm>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicProvider {
    pub id: String,
    pub display_name: String,
    pub button_label: String,
    pub start_url: String,
    pub provider_logout_supported: bool,
}

#[derive(Debug)]
struct StoredTransaction {
    v4_request: Option<String>,
    provider_id: String,
    redirect_uri: String,
    state_hash: String,
    nonce: String,
    pkce_verifier: String,
    source_ip: IpAddr,
    started_at_unix_secs: u64,
    expires: Instant,
    created: Instant,
    target: AuthorizationTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthorizationTarget {
    Browser,
    MacOs {
        code_challenge: String,
        callback: NativeCallbackScheme,
    },
    BrowserShell {
        code_challenge: String,
        handoff_challenge: String,
    },
}

#[derive(Debug)]
pub struct OidcTransaction {
    v4_request: Option<String>,
    provider_id: String,
    redirect_uri: String,
    nonce: String,
    pkce_verifier: String,
    started_at_unix_secs: u64,
    target: AuthorizationTarget,
}

#[derive(Debug)]
pub struct StartedAuthorization {
    pub location: String,
    pub cookie_token: String,
}

#[derive(Debug, Default)]
pub struct OidcTransactions {
    v4_attempts: parking_lot::Mutex<std::collections::VecDeque<(IpAddr, Instant)>>,
    entries: parking_lot::Mutex<HashMap<String, StoredTransaction>>,
    passkey_entries: parking_lot::Mutex<HashMap<String, StoredPasskeyTransaction>>,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    #[serde(default)]
    access_token: String,
    token_type: String,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    id_token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    pub issuer: String,
    pub subject: String,
    pub session_id: Option<String>,
    pub issued_at: u64,
    pub authenticated_at: Option<u64>,
    pub authentication_context: Option<String>,
    pub authentication_methods: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedLogout {
    pub issuer: String,
    pub subject: Option<String>,
    pub session_id: Option<String>,
    pub token_id: String,
    pub issued_at: u64,
    pub expires_at: u64,
}

#[derive(Serialize)]
struct ClientAssertionHeader<'a> {
    alg: &'static str,
    kid: &'a str,
    typ: &'static str,
}

#[derive(Serialize)]
struct ClientAssertionClaims<'a> {
    iss: &'a str,
    sub: &'a str,
    aud: &'a str,
    jti: &'a str,
    iat: u64,
    exp: u64,
}

#[derive(Serialize)]
struct AppleClientSecretClaims<'a> {
    iss: &'a str,
    sub: &'a str,
    aud: &'static str,
    iat: u64,
    exp: u64,
}

#[derive(Deserialize)]
struct IdTokenHeader {
    alg: String,
    kid: String,
    #[serde(default)]
    typ: Option<String>,
}

#[derive(Deserialize)]
struct IdTokenClaims {
    iss: String,
    sub: String,
    aud: Audience,
    #[serde(default)]
    azp: Option<String>,
    nonce: String,
    iat: u64,
    exp: u64,
    #[serde(default)]
    auth_time: Option<u64>,
    #[serde(default)]
    acr: Option<String>,
    #[serde(default)]
    amr: Vec<String>,
    #[serde(default)]
    sid: Option<String>,
}

#[derive(Deserialize)]
struct LogoutTokenClaims {
    iss: String,
    #[serde(default)]
    sub: Option<String>,
    aud: Audience,
    iat: u64,
    exp: u64,
    jti: String,
    events: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    sid: Option<String>,
    #[serde(default)]
    nonce: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    fn contains(&self, expected: &str) -> bool {
        match self {
            Self::One(value) => value == expected,
            Self::Many(values) => values.iter().any(|value| value == expected),
        }
    }

    fn requires_authorized_party(&self) -> bool {
        matches!(self, Self::Many(values) if values.len() > 1)
    }
}

#[derive(Debug, Deserialize)]
struct JsonWebKeySet {
    keys: Vec<JsonWebKey>,
}

#[derive(Debug, Deserialize)]
struct JsonWebKey {
    kty: String,
    kid: String,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default)]
    crv: Option<String>,
    #[serde(default)]
    x: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default, rename = "use")]
    usage: Option<String>,
    #[serde(default)]
    key_ops: Option<Vec<String>>,
}

impl JsonWebKeySet {
    fn signing_key(&self, key_id: &str, algorithm: &str) -> Option<&JsonWebKey> {
        if self.keys.is_empty() || self.keys.len() > 64 {
            return None;
        }
        let mut matches = self.keys.iter().filter(|key| {
            key.kid == key_id
                && key.alg.as_deref().is_none_or(|value| value == algorithm)
                && key.usage.as_deref().is_none_or(|value| value == "sig")
                && key
                    .key_ops
                    .as_ref()
                    .is_none_or(|operations| operations.iter().any(|value| value == "verify"))
        });
        let selected = matches.next()?;
        matches.next().is_none().then_some(selected)
    }
}

impl OidcProvider {
    #[cfg(any(test, feature = "test-support"))]
    pub fn load_plugin_json(
        contract_json: &[u8],
        runtime: OidcProviderRuntimeDocument,
    ) -> Result<Self> {
        let contract: AuthenticationProviderContract = serde_json::from_slice(contract_json)?;
        Self::load_plugin(&contract, runtime)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn cardea_device_fixture(origin: &str) -> Self {
        let signing = SigningKey::from_bytes(&[7; 32]);
        let mut provider = provider_with_pinned_key(&signing);
        provider.issuer = origin.into();
        provider.token_endpoint = format!("{origin}/oauth2/token");
        provider.client_authentication = RuntimeClientAuthentication::PrivateKeyJwtEd25519 {
            key_id: "fixture".into(),
            signing_seed: [7; 32],
        };
        provider
    }
    pub fn load_plugin(
        contract: &AuthenticationProviderContract,
        runtime: OidcProviderRuntimeDocument,
    ) -> Result<Self> {
        let AuthenticationProtocol::OpenIdConnect(protocol) = &contract.protocol else {
            anyhow::bail!("configured Authentication Provider does not select the OIDC driver");
        };
        validate_plugin_identity(contract, &runtime)?;
        reject_v4_endpoints(
            [
                protocol.issuer.as_str(),
                &protocol.authorization_endpoint,
                &protocol.token_endpoint,
                &protocol.jwks_uri,
            ]
            .into_iter()
            .chain(protocol.pushed_authorization_request_endpoint.as_deref())
            .chain(protocol.end_session_endpoint.as_deref()),
        )?;
        let issuer = exact_https_url(&protocol.issuer)?;
        anyhow::ensure!(
            issuer.query().is_none(),
            "OIDC issuer must not contain a query"
        );
        let authorization_endpoint = exact_https_url(&protocol.authorization_endpoint)?;
        let pushed_authorization_request_endpoint = protocol
            .pushed_authorization_request_endpoint
            .as_deref()
            .map(exact_https_url)
            .transpose()?
            .map(Into::into);
        let token_endpoint = exact_https_url(&protocol.token_endpoint)?.into();
        let jwks_uri = exact_https_url(&protocol.jwks_uri)?.into();
        let end_session_endpoint = protocol
            .end_session_endpoint
            .as_deref()
            .map(exact_https_url)
            .transpose()?;
        let redirect = exact_https_url(&runtime.redirect_uri)?;
        let scoped_callback = format!("/api/auth/providers/{}/callback", contract.id);
        let legacy_cardea_callback =
            contract.id == "cardea" && redirect.path() == "/api/auth/oidc/callback";
        anyhow::ensure!(
            (redirect.path() == scoped_callback || legacy_cardea_callback)
                && redirect.query().is_none(),
            "OIDC redirect_uri must use the configured provider callback"
        );
        let post_logout_redirect_uri = runtime
            .post_logout_redirect_uri
            .as_deref()
            .map(|value| validate_post_logout_redirect_uri(value, &redirect))
            .transpose()?;
        anyhow::ensure!(
            post_logout_redirect_uri.is_none() || end_session_endpoint.is_some(),
            "OIDC post-logout redirect requires an end-session endpoint"
        );
        validate_max_age_parameter(&protocol.authorization_parameters)?;
        let account = crate::credentials::normalize_username(&runtime.account)
            .context("normalizing OIDC account mapping")?;
        let admin_account = runtime
            .admin_account
            .as_deref()
            .map(crate::credentials::normalize_username)
            .transpose()
            .context("normalizing OIDC admin account mapping")?;
        let client_authentication = match runtime.client_authentication {
            OidcRuntimeClientAuthentication::ClientSecretPost { client_secret_file } => {
                anyhow::ensure!(
                    protocol
                        .client_authentication_methods
                        .contains(&OidcClientAuthenticationMethod::ClientSecretPost),
                    "Authentication Provider does not allow client_secret_post"
                );
                let secret = read_secret_text(&client_secret_file, "OIDC client secret")?;
                anyhow::ensure!(
                    secret.len() <= 4_096 && !secret.chars().any(char::is_control),
                    "OIDC client secret is invalid"
                );
                RuntimeClientAuthentication::ClientSecretPost(secret)
            }
            OidcRuntimeClientAuthentication::PrivateKeyJwtEd25519 {
                key_id,
                private_key_file,
            } => {
                anyhow::ensure!(
                    protocol
                        .client_authentication_methods
                        .contains(&OidcClientAuthenticationMethod::PrivateKeyJwtEd25519),
                    "Authentication Provider does not allow Ed25519 private_key_jwt"
                );
                anyhow::ensure!(
                    valid_oidc_token(&key_id, 255),
                    "OIDC client key id is invalid"
                );
                anyhow::ensure!(
                    private_key_file.is_absolute(),
                    "OIDC client private key file must be absolute"
                );
                let private: PrivateJwk =
                    serde_json::from_slice(&read_protected_file(&private_key_file)?)
                        .context("decoding OIDC client private JWK")?;
                anyhow::ensure!(
                    private.kty == "OKP" && private.crv == "Ed25519",
                    "OIDC client key must be Ed25519"
                );
                let signing_seed = decode_32(&private.d, "OIDC client private key")?;
                let public = decode_32(&private.x, "OIDC client public key")?;
                anyhow::ensure!(
                    SigningKey::from_bytes(&signing_seed)
                        .verifying_key()
                        .as_bytes()
                        == &public,
                    "OIDC client private JWK is inconsistent"
                );
                RuntimeClientAuthentication::PrivateKeyJwtEd25519 {
                    key_id,
                    signing_seed,
                }
            }
            OidcRuntimeClientAuthentication::AppleClientSecretEs256 {
                team_id,
                key_id,
                private_key_file,
            } => {
                anyhow::ensure!(
                    protocol
                        .client_authentication_methods
                        .contains(&OidcClientAuthenticationMethod::AppleClientSecretEs256),
                    "Authentication Provider does not allow Apple client-secret JWT"
                );
                anyhow::ensure!(
                    valid_identifier(&team_id) && valid_identifier(&key_id),
                    "Apple OIDC identifiers are invalid"
                );
                let pem = read_secret_text(&private_key_file, "Apple private key")?;
                let signing_key = P256SigningKey::from_pkcs8_pem(&pem)
                    .context("decoding Apple ES256 private key")?;
                RuntimeClientAuthentication::AppleClientSecretEs256 {
                    team_id,
                    key_id,
                    signing_key,
                }
            }
        };
        let http = build_oidc_http_client()?;
        Ok(Self {
            id: contract.id.clone(),
            display_name: contract.display_name.clone(),
            button_label: contract.button_label.clone(),
            issuer: protocol.issuer.clone(),
            authorization_endpoint,
            pushed_authorization_request_endpoint,
            token_endpoint,
            jwks_uri: Some(jwks_uri),
            end_session_endpoint,
            post_logout_redirect_uri,
            scopes: protocol.scopes.join(" "),
            authorization_parameters: protocol.authorization_parameters.clone(),
            client_id: runtime.client_id,
            client_authentication,
            id_token_verifier: IdTokenVerifier::Jwks {
                allowed_algorithms: protocol.id_token_signing_algorithms.clone(),
            },
            subject: runtime.subject,
            account,
            admin_account,
            redirect_uri: runtime.redirect_uri,
            http,
        })
    }

    #[must_use]
    pub fn public(&self) -> PublicProvider {
        let start_url = if self.id == "cardea"
            && Url::parse(&self.redirect_uri)
                .is_ok_and(|redirect| redirect.path() == "/api/auth/oidc/callback")
        {
            "/api/auth/oidc/start".to_owned()
        } else {
            format!("/api/auth/providers/{}/start", self.id)
        };
        PublicProvider {
            id: self.id.clone(),
            display_name: self.display_name.clone(),
            button_label: self.button_label.clone(),
            start_url,
            provider_logout_supported: self.end_session_endpoint.is_some(),
        }
    }

    #[must_use]
    pub fn requires_cross_site_post_cookie(&self) -> bool {
        self.authorization_parameters
            .get("response_mode")
            .is_some_and(|value| value == "form_post")
    }

    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    #[must_use]
    pub fn matches_issuer(&self, candidate: &str) -> bool {
        constant_time_equal(self.issuer.as_bytes(), candidate.as_bytes())
    }

    #[must_use]
    pub fn callback_path(&self) -> String {
        Url::parse(&self.redirect_uri)
            .map(|url| url.path().to_owned())
            .unwrap_or_else(|_| format!("/api/auth/providers/{}/callback", self.id))
    }

    /// Select the transition callback only for an exact companion origin,
    /// never for a host supplied by an untrusted query. Server callers must
    /// first attest the external request origin at their trusted TLS proxy.
    #[must_use]
    pub fn for_public_origin(&self, origin: &str) -> std::borrow::Cow<'_, Self> {
        if self.v4().is_some() {
            return std::borrow::Cow::Borrowed(self);
        }
        let Ok(mut redirect) = Url::parse(&self.redirect_uri) else {
            return std::borrow::Cow::Borrowed(self);
        };
        if crate::product_auth::paired_public_origin(&redirect.origin().ascii_serialization())
            != Some(origin)
        {
            return std::borrow::Cow::Borrowed(self);
        }
        // The pair is from operator configuration, not arbitrary host input.
        let host = origin
            .strip_prefix("https://")
            .expect("HTTPS transition origin");
        if redirect.set_host(Some(host)).is_err() {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut provider = self.clone();
        provider.redirect_uri = redirect.into();
        // Construction already validated the fixed same-origin logout
        // completion path; select its registered transition alias too.
        if let Some(logout) = provider.post_logout_redirect_uri.as_mut()
            && logout.set_host(Some(host)).is_err()
        {
            return std::borrow::Cow::Borrowed(self);
        }
        std::borrow::Cow::Owned(provider)
    }

    #[must_use]
    pub fn account(&self) -> &str {
        &self.account
    }

    #[must_use]
    pub fn accepts_identity(&self, identity: &VerifiedIdentity) -> bool {
        constant_time_equal(identity.issuer.as_bytes(), self.issuer.as_bytes())
            && constant_time_equal(identity.subject.as_bytes(), self.subject.as_bytes())
    }

    #[must_use]
    pub fn rp_logout_location(&self) -> Option<String> {
        let mut endpoint = self.end_session_endpoint.clone()?;
        endpoint
            .query_pairs_mut()
            .append_pair("client_id", &self.client_id);
        if let Some(redirect) = self.post_logout_redirect_uri.as_ref() {
            endpoint
                .query_pairs_mut()
                .append_pair("post_logout_redirect_uri", redirect.as_str());
        }
        Some(endpoint.into())
    }

    #[must_use]
    pub fn admin_account(&self) -> Option<&str> {
        self.admin_account.as_deref()
    }

    fn append_client_authentication(
        &self,
        form: &mut Vec<(String, String)>,
        audience: &str,
        now: u64,
    ) -> Result<()> {
        match &self.client_authentication {
            RuntimeClientAuthentication::CardeaV4(_) => {
                anyhow::bail!("legacy client authentication disabled")
            }
            RuntimeClientAuthentication::ClientSecretPost(secret) => {
                form.push(("client_secret".to_owned(), secret.clone()));
            }
            RuntimeClientAuthentication::PrivateKeyJwtEd25519 {
                key_id,
                signing_seed,
            } => {
                let assertion_id = new_session_token()?;
                let assertion = client_assertion(
                    signing_seed,
                    key_id,
                    &self.client_id,
                    audience,
                    &assertion_id,
                    now,
                )
                .context("building OIDC client assertion")?;
                form.push((
                    "client_assertion_type".to_owned(),
                    CLIENT_ASSERTION_TYPE.to_owned(),
                ));
                form.push(("client_assertion".to_owned(), assertion));
            }
            RuntimeClientAuthentication::AppleClientSecretEs256 {
                team_id,
                key_id,
                signing_key,
            } => {
                form.push((
                    "client_secret".to_owned(),
                    apple_client_secret(signing_key, team_id, key_id, &self.client_id, now)
                        .context("building Apple client secret")?,
                ));
            }
        }
        Ok(())
    }

    fn authorization_parameters(
        &self,
        state: &str,
        nonce: &str,
        challenge: &str,
    ) -> Vec<(String, String)> {
        let mut parameters = vec![
            ("response_type".to_owned(), "code".to_owned()),
            ("client_id".to_owned(), self.client_id.clone()),
            ("redirect_uri".to_owned(), self.redirect_uri.clone()),
            ("scope".to_owned(), self.scopes.clone()),
            ("state".to_owned(), state.to_owned()),
            ("nonce".to_owned(), nonce.to_owned()),
            ("code_challenge".to_owned(), challenge.to_owned()),
            ("code_challenge_method".to_owned(), "S256".to_owned()),
        ];
        parameters.extend(
            self.authorization_parameters
                .iter()
                .map(|(name, value)| (name.clone(), value.clone())),
        );
        parameters
    }

    fn pushed_authorization_location(&self, pushed: PushedAuthorizationResponse) -> Result<String> {
        let request_uri = Url::parse(&pushed.request_uri)
            .context("OIDC pushed authorization request URI is invalid")?;
        anyhow::ensure!(
            pushed.request_uri.len() <= 2_048
                && matches!(request_uri.scheme(), "https" | "urn")
                && request_uri.fragment().is_none()
                && (1..=TRANSACTION_TTL.as_secs()).contains(&pushed.expires_in),
            "OIDC pushed authorization response policy mismatch"
        );
        let mut authorization = self.authorization_endpoint.clone();
        authorization.query_pairs_mut().extend_pairs([
            ("client_id", self.client_id.as_str()),
            ("request_uri", pushed.request_uri.as_str()),
        ]);
        Ok(authorization.into())
    }

    async fn authorization_location(
        &self,
        state: &str,
        nonce: &str,
        challenge: &str,
    ) -> Result<String> {
        let mut parameters = self.authorization_parameters(state, nonce, challenge);

        if let Some(profile) = self.v4() {
            return profile.par(self, parameters).await;
        }
        let Some(endpoint) = self.pushed_authorization_request_endpoint.as_deref() else {
            let mut authorization = self.authorization_endpoint.clone();
            authorization.query_pairs_mut().extend_pairs(parameters);
            return Ok(authorization.into());
        };

        self.append_client_authentication(&mut parameters, endpoint, now_seconds()?)?;
        let response = self
            .http
            .post(endpoint)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .form(&parameters)
            .send()
            .await
            .context("pushing OIDC authorization request")?;
        anyhow::ensure!(
            response.status().is_success(),
            "OIDC pushed authorization request rejected"
        );
        anyhow::ensure!(
            response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.split(';').next() == Some("application/json")),
            "OIDC pushed authorization endpoint returned an invalid content type"
        );
        let bytes = read_bounded_bytes(
            response,
            MAX_PAR_RESPONSE_BYTES,
            "OIDC pushed authorization response",
        )
        .await?;
        let pushed: PushedAuthorizationResponse = serde_json::from_slice(&bytes)
            .context("decoding OIDC pushed authorization response")?;
        self.pushed_authorization_location(pushed)
    }

    pub async fn exchange(
        &self,
        transaction: &OidcTransaction,
        code: &str,
    ) -> Result<VerifiedIdentity> {
        anyhow::ensure!(
            self.v4().is_none() && transaction.v4_request.is_none(),
            "v4 requires durable admission"
        );
        anyhow::ensure!(valid_authorization_code(code), "invalid authorization code");
        let now = now_seconds()?;
        anyhow::ensure!(transaction.provider_id == self.id, "OIDC provider mismatch");
        anyhow::ensure!(
            transaction.matches_redirect(self),
            "OIDC redirect URI changed since authorization began"
        );
        let mut form = vec![
            ("grant_type".to_owned(), "authorization_code".to_owned()),
            ("client_id".to_owned(), self.client_id.clone()),
            ("code".to_owned(), code.to_owned()),
            ("redirect_uri".to_owned(), self.redirect_uri.clone()),
            (
                "code_verifier".to_owned(),
                transaction.pkce_verifier.clone(),
            ),
        ];
        self.append_client_authentication(&mut form, &self.token_endpoint, now)?;
        let response = self
            .http
            .post(&self.token_endpoint)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .form(&form)
            .send()
            .await
            .context("exchanging OIDC authorization code")?;
        anyhow::ensure!(
            response.status().is_success(),
            "OIDC token exchange rejected"
        );
        anyhow::ensure!(
            response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.split(';').next() == Some("application/json")),
            "OIDC token endpoint returned an invalid content type"
        );
        let bytes =
            read_bounded_bytes(response, MAX_TOKEN_RESPONSE_BYTES, "OIDC token response").await?;
        let token: TokenResponse =
            serde_json::from_slice(&bytes).context("decoding OIDC token response")?;
        anyhow::ensure!(
            token.token_type.eq_ignore_ascii_case("Bearer")
                && !token.access_token.is_empty()
                && !token.id_token.is_empty(),
            "OIDC token response policy mismatch"
        );
        if let Some(expires_in) = token.expires_in {
            anyhow::ensure!(
                (1..=3_600).contains(&expires_in),
                "OIDC token lifetime is invalid"
            );
        }
        if let Some(scope) = token.scope.as_deref() {
            anyhow::ensure!(
                scope.split_whitespace().any(|value| value == "openid"),
                "OIDC scope mismatch"
            );
        }
        let _ = token.access_token;
        let _ = token.refresh_token;
        let identity = self
            .verify_id_token(&token.id_token, &transaction.nonce, now)
            .await
            .context("OIDC ID token verification failed")?;
        if let Some(raw_max_age) = self.authorization_parameters.get("max_age") {
            let max_age_secs: u64 = raw_max_age
                .parse()
                .context("invalid OIDC max_age configuration")?;
            enforce_max_age(&identity, max_age_secs, transaction.started_at_unix_secs)?;
        }
        anyhow::ensure!(
            identity.subject == self.subject,
            "OIDC subject is not allowed"
        );
        Ok(identity)
    }

    async fn verify_id_token(
        &self,
        token: &str,
        nonce: &str,
        now: u64,
    ) -> Option<VerifiedIdentity> {
        let decoded = decode_id_token(token, &self.issuer, &self.client_id, nonce, now)?;
        self.verify_signature(&decoded.header, &decoded.signature, &decoded.signing_input)
            .await?;
        Some(verified_identity(decoded.claims))
    }

    pub async fn verify_logout_token(&self, token: &str, now: u64) -> Option<VerifiedLogout> {
        if self.v4().is_some() {
            return None;
        }
        let decoded = decode_logout_token(token, &self.issuer, &self.client_id, now)?;
        self.verify_signature(&decoded.header, &decoded.signature, &decoded.signing_input)
            .await?;
        Some(VerifiedLogout {
            issuer: decoded.claims.iss,
            subject: decoded.claims.sub,
            session_id: decoded.claims.sid,
            token_id: decoded.claims.jti,
            issued_at: decoded.claims.iat,
            expires_at: decoded.claims.exp,
        })
    }

    async fn verify_signature(
        &self,
        header: &IdTokenHeader,
        signature: &[u8],
        signing_input: &str,
    ) -> Option<()> {
        match &self.id_token_verifier {
            IdTokenVerifier::PinnedEd25519 {
                key_id,
                verifying_key,
            } => {
                if header.alg != "EdDSA" || header.kid != *key_id {
                    return None;
                }
                let signature_bytes: [u8; 64] = signature.try_into().ok()?;
                VerifyingKey::from_bytes(verifying_key)
                    .ok()?
                    .verify(
                        signing_input.as_bytes(),
                        &Signature::from_bytes(&signature_bytes),
                    )
                    .ok()?;
            }
            IdTokenVerifier::Jwks { allowed_algorithms } => {
                let algorithm = match header.alg.as_str() {
                    "EdDSA" => OidcIdTokenAlgorithm::EdDSA,
                    "RS256" => OidcIdTokenAlgorithm::RS256,
                    _ => return None,
                };
                if !allowed_algorithms.contains(&algorithm) {
                    return None;
                }
                let response = self.http.get(self.jwks_uri.as_deref()?).send().await.ok()?;
                if !response.status().is_success() {
                    return None;
                }
                let bytes =
                    read_bounded_bytes(response, MAX_JWKS_RESPONSE_BYTES, "OIDC JWKS response")
                        .await
                        .ok()?;
                let set: JsonWebKeySet = serde_json::from_slice(&bytes).ok()?;
                let key = set.signing_key(&header.kid, &header.alg)?;
                match algorithm {
                    OidcIdTokenAlgorithm::EdDSA => {
                        if key.kty != "OKP" || key.crv.as_deref() != Some("Ed25519") {
                            return None;
                        }
                        let verifying_key = decode_32(key.x.as_deref()?, "OIDC JWKS key").ok()?;
                        let signature_bytes: [u8; 64] = signature.try_into().ok()?;
                        VerifyingKey::from_bytes(&verifying_key)
                            .ok()?
                            .verify(
                                signing_input.as_bytes(),
                                &Signature::from_bytes(&signature_bytes),
                            )
                            .ok()?;
                    }
                    OidcIdTokenAlgorithm::RS256 => {
                        if key.kty != "RSA" {
                            return None;
                        }
                        let modulus = base64::engine::general_purpose::URL_SAFE_NO_PAD
                            .decode(key.n.as_deref()?)
                            .ok()?;
                        let exponent = base64::engine::general_purpose::URL_SAFE_NO_PAD
                            .decode(key.e.as_deref()?)
                            .ok()?;
                        RsaPublicKeyComponents {
                            n: &modulus,
                            e: &exponent,
                        }
                        .verify(
                            &RSA_PKCS1_2048_8192_SHA256,
                            signing_input.as_bytes(),
                            signature,
                        )
                        .ok()?;
                    }
                }
            }
        }
        Some(())
    }
}

#[must_use]
pub fn transaction_cookie(token: &str, secure: bool, cross_site_post: bool) -> String {
    transaction_cookie_for_path(token, "/api/auth", secure, cross_site_post)
}

#[must_use]
pub fn transaction_cookie_for_path(
    token: &str,
    path: &str,
    secure: bool,
    cross_site_post: bool,
) -> String {
    let same_site = if cross_site_post { "None" } else { "Lax" };
    let mut cookie = format!(
        "{TRANSACTION_COOKIE}={token}; Path={path}; HttpOnly; SameSite={same_site}; Max-Age={}",
        TRANSACTION_TTL.as_secs()
    );
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

#[must_use]
pub fn clear_transaction_cookie(secure: bool) -> String {
    clear_transaction_cookie_for_path("/api/auth", secure, false)
}

#[must_use]
pub fn clear_transaction_cookie_for_path(
    path: &str,
    secure: bool,
    cross_site_post: bool,
) -> String {
    let same_site = if cross_site_post { "None" } else { "Lax" };
    let mut cookie =
        format!("{TRANSACTION_COOKIE}=; Path={path}; HttpOnly; SameSite={same_site}; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn build_oidc_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .context("building OIDC HTTP client")
}

fn validate_plugin_identity(
    contract: &AuthenticationProviderContract,
    runtime: &OidcProviderRuntimeDocument,
) -> Result<()> {
    anyhow::ensure!(
        valid_identifier(&contract.id),
        "authentication Plugin id is invalid"
    );
    anyhow::ensure!(
        valid_label(&contract.display_name, 64) && valid_label(&contract.button_label, 80),
        "authentication Plugin labels are invalid"
    );
    anyhow::ensure!(
        valid_oidc_token(&runtime.client_id, 255),
        "OIDC client id is invalid"
    );
    anyhow::ensure!(valid_subject(&runtime.subject), "OIDC subject is invalid");
    Ok(())
}

fn validate_max_age_parameter(parameters: &BTreeMap<String, String>) -> Result<()> {
    if let Some(raw_max_age) = parameters.get("max_age") {
        let parsed: u64 = raw_max_age
            .parse()
            .context("OIDC max_age authorization parameter must be an integer")?;
        anyhow::ensure!(
            parsed <= 365 * 86_400,
            "OIDC max_age authorization parameter exceeds maximum bound"
        );
    }
    Ok(())
}

fn enforce_max_age(
    identity: &VerifiedIdentity,
    max_age_secs: u64,
    started_at_unix_secs: u64,
) -> Result<()> {
    let auth_time = identity
        .authenticated_at
        .context("OIDC ID token missing required auth_time for max_age")?;
    anyhow::ensure!(
        auth_time.saturating_add(max_age_secs).saturating_add(60) >= started_at_unix_secs,
        "OIDC auth_time is older than required max_age"
    );
    Ok(())
}

async fn read_bounded_bytes(
    mut response: reqwest::Response,
    max_bytes: usize,
    label: &str,
) -> Result<Vec<u8>> {
    anyhow::ensure!(
        response
            .content_length()
            .is_none_or(|length| length <= max_bytes as u64),
        "{label} is too large"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .with_context(|| format!("reading {label}"))?
    {
        anyhow::ensure!(
            chunk.len() <= max_bytes.saturating_sub(bytes.len()),
            "{label} is too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn read_protected_file(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("opening protected file {}", path.display()))?;
    let metadata = file.metadata().context("inspecting protected file")?;
    anyhow::ensure!(metadata.is_file(), "protected file must be regular");
    anyhow::ensure!(
        metadata.mode() & 0o077 == 0,
        "protected file permissions are too broad"
    );
    anyhow::ensure!(
        metadata.len() <= MAX_SECRET_BYTES,
        "protected file is too large"
    );
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_SECRET_BYTES + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_SECRET_BYTES,
        "protected file is too large"
    );
    Ok(bytes)
}

fn read_secret_text(path: &Path, label: &str) -> Result<String> {
    anyhow::ensure!(path.is_absolute(), "{label} file must be absolute");
    let bytes = read_protected_file(path)?;
    let value = std::str::from_utf8(&bytes)
        .with_context(|| format!("decoding {label}"))?
        .trim()
        .to_owned();
    anyhow::ensure!(!value.is_empty(), "{label} is empty");
    Ok(value)
}

fn decode_32(value: &str, label: &str) -> Result<[u8; 32]> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value)
        .with_context(|| format!("decoding {label}"))?
        .try_into()
        .map_err(|_| anyhow::anyhow!("{label} must be 32 bytes"))
}

/// Exact S256 verifier contract shared with Cardea's canonical consumer SDK.
#[must_use]
pub fn pkce_challenge(verifier: &str) -> Option<String> {
    valid_pkce_verifier(verifier).then(|| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
    })
}

fn client_assertion(
    signing_seed: &[u8; 32],
    key_id: &str,
    client_id: &str,
    token_endpoint: &str,
    assertion_id: &str,
    now: u64,
) -> Option<String> {
    #[cfg(any(test, feature = "test-support"))]
    let fixture_endpoint = Url::parse(token_endpoint)
        .is_ok_and(|url| url.scheme() == "http" && url.host_str() == Some("127.0.0.1"));
    #[cfg(not(any(test, feature = "test-support")))]
    let fixture_endpoint = false;
    if !valid_oidc_token(key_id, 255)
        || !valid_oidc_token(client_id, 255)
        || !valid_identifier(assertion_id)
        || (exact_https_url(token_endpoint).is_err() && !fixture_endpoint)
    {
        return None;
    }
    let header = encode_json(&ClientAssertionHeader {
        alg: "EdDSA",
        kid: key_id,
        typ: "JWT",
    })?;
    let claims = encode_json(&ClientAssertionClaims {
        iss: client_id,
        sub: client_id,
        aud: token_endpoint,
        jti: assertion_id,
        iat: now,
        exp: now.checked_add(300)?,
    })?;
    let signing_input = format!("{header}.{claims}");
    let signature = SigningKey::from_bytes(signing_seed).sign(signing_input.as_bytes());
    Some(format!(
        "{signing_input}.{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

fn apple_client_secret(
    signing_key: &P256SigningKey,
    team_id: &str,
    key_id: &str,
    client_id: &str,
    now: u64,
) -> Option<String> {
    if !valid_identifier(team_id) || !valid_identifier(key_id) || !valid_oidc_token(client_id, 255)
    {
        return None;
    }
    let header = encode_json(&ClientAssertionHeader {
        alg: "ES256",
        kid: key_id,
        typ: "JWT",
    })?;
    let claims = encode_json(&AppleClientSecretClaims {
        iss: team_id,
        sub: client_id,
        aud: "https://appleid.apple.com",
        iat: now,
        exp: now.checked_add(300)?,
    })?;
    let signing_input = format!("{header}.{claims}");
    let signature: P256Signature = signing_key.sign(signing_input.as_bytes());
    Some(format!(
        "{signing_input}.{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

struct DecodedIdToken {
    header: IdTokenHeader,
    claims: IdTokenClaims,
    signature: Vec<u8>,
    signing_input: String,
}

struct DecodedLogoutToken {
    header: IdTokenHeader,
    claims: LogoutTokenClaims,
    signature: Vec<u8>,
    signing_input: String,
}

fn decode_logout_token(
    token: &str,
    issuer: &str,
    client_id: &str,
    now: u64,
) -> Option<DecodedLogoutToken> {
    const BACKCHANNEL_LOGOUT_EVENT: &str = "http://schemas.openid.net/event/backchannel-logout";
    if token.len() > MAX_JWT_BYTES
        || !valid_oidc_token(client_id, 255)
        || exact_https_url(issuer).is_err()
    {
        return None;
    }
    let mut segments = token.split('.');
    let (header, claims, signature, None) = (
        segments.next()?,
        segments.next()?,
        segments.next()?,
        segments.next(),
    ) else {
        return None;
    };
    let header_value: IdTokenHeader = decode_json(header)?;
    if header_value.kid.is_empty()
        || header_value
            .typ
            .as_deref()
            .is_some_and(|value| !matches!(value, "JWT" | "logout+jwt"))
    {
        return None;
    }
    let claims_value: LogoutTokenClaims = decode_json(claims)?;
    let event = claims_value.events.get(BACKCHANNEL_LOGOUT_EVENT)?;
    if claims_value.iss != issuer
        || !claims_value.aud.contains(client_id)
        || claims_value.nonce.is_some()
        || !event.as_object().is_some_and(serde_json::Map::is_empty)
        || !valid_oidc_token(&claims_value.jti, 512)
        || claims_value
            .sub
            .as_deref()
            .is_some_and(|subject| !valid_subject(subject))
        || claims_value
            .sid
            .as_deref()
            .is_some_and(|session_id| !valid_oidc_token(session_id, 255))
        || (claims_value.sub.is_none() && claims_value.sid.is_none())
        || claims_value.iat > now.saturating_add(60)
        || claims_value.exp <= claims_value.iat
        || claims_value.exp <= now
        || claims_value.exp > claims_value.iat.checked_add(3_600)?
    {
        return None;
    }
    Some(DecodedLogoutToken {
        header: header_value,
        claims: claims_value,
        signature: base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(signature)
            .ok()?,
        signing_input: format!("{header}.{claims}"),
    })
}

fn decode_id_token(
    token: &str,
    issuer: &str,
    client_id: &str,
    nonce: &str,
    now: u64,
) -> Option<DecodedIdToken> {
    if token.len() > MAX_JWT_BYTES
        || !valid_oidc_token(client_id, 255)
        || !valid_opaque_value(nonce)
        || exact_https_url(issuer).is_err()
    {
        return None;
    }
    let mut segments = token.split('.');
    let (header, claims, signature, None) = (
        segments.next()?,
        segments.next()?,
        segments.next()?,
        segments.next(),
    ) else {
        return None;
    };
    let header_value: IdTokenHeader = decode_json(header)?;
    if header_value.kid.is_empty()
        || header_value
            .typ
            .as_deref()
            .is_some_and(|value| value != "JWT")
    {
        return None;
    }
    let claims_value: IdTokenClaims = decode_json(claims)?;
    if claims_value.iss != issuer
        || !claims_value.aud.contains(client_id)
        || (claims_value.aud.requires_authorized_party()
            && claims_value.azp.as_deref() != Some(client_id))
        || claims_value
            .azp
            .as_deref()
            .is_some_and(|authorized_party| authorized_party != client_id)
        || claims_value.nonce != nonce
        || !valid_subject(&claims_value.sub)
        || claims_value
            .sid
            .as_deref()
            .is_some_and(|value| !valid_oidc_token(value, 255))
        || claims_value.iat > now.saturating_add(60)
        || claims_value
            .auth_time
            .is_some_and(|authenticated_at| authenticated_at > claims_value.iat)
        || claims_value
            .acr
            .as_deref()
            .is_some_and(|value| !valid_label(value, MAX_AUTHENTICATION_CONTEXT_BYTES))
        || claims_value.amr.len() > MAX_AUTHENTICATION_METHODS
        || claims_value
            .amr
            .iter()
            .any(|value| !valid_label(value, MAX_AUTHENTICATION_METHOD_BYTES))
        || claims_value.amr.iter().collect::<BTreeSet<_>>().len() != claims_value.amr.len()
        || claims_value.exp <= now
        || claims_value.exp > claims_value.iat.checked_add(3_600)?
    {
        return None;
    }
    Some(DecodedIdToken {
        header: header_value,
        claims: claims_value,
        signature: base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(signature)
            .ok()?,
        signing_input: format!("{header}.{claims}"),
    })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn verify_id_token(
    token: &str,
    verifying_key: &[u8; 32],
    key_id: &str,
    issuer: &str,
    client_id: &str,
    nonce: &str,
    now: u64,
) -> Option<VerifiedIdentity> {
    let decoded = decode_id_token(token, issuer, client_id, nonce, now)?;
    if decoded.header.alg != "EdDSA" || decoded.header.kid != key_id {
        return None;
    }
    let signature_bytes: [u8; 64] = decoded.signature.try_into().ok()?;
    let signature = Signature::from_bytes(&signature_bytes);
    VerifyingKey::from_bytes(verifying_key)
        .ok()?
        .verify(decoded.signing_input.as_bytes(), &signature)
        .ok()?;
    Some(verified_identity(decoded.claims))
}

fn verified_identity(claims: IdTokenClaims) -> VerifiedIdentity {
    VerifiedIdentity {
        issuer: claims.iss,
        subject: claims.sub,
        session_id: claims.sid,
        issued_at: claims.iat,
        authenticated_at: claims.auth_time,
        authentication_context: claims.acr,
        authentication_methods: claims.amr,
    }
}

fn encode_json<T: Serialize>(value: &T) -> Option<String> {
    Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(value).ok()?))
}

fn decode_json<T: for<'de> Deserialize<'de>>(value: &str) -> Option<T> {
    serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(value)
            .ok()?,
    )
    .ok()
}

fn exact_https_origin(value: &str) -> Result<Url> {
    let url = exact_https_url(value)?;
    anyhow::ensure!(
        url.path() == "/" && url.query().is_none() && !value.ends_with('/'),
        "OIDC issuer must be an exact HTTPS origin without a trailing slash"
    );
    Ok(url)
}

fn exact_https_url(value: &str) -> Result<Url> {
    let url = Url::parse(value).context("parsing OIDC HTTPS URL")?;
    anyhow::ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "OIDC URLs must use HTTPS without credentials or fragments"
    );
    Ok(url)
}

fn validate_post_logout_redirect_uri(value: &str, login_redirect: &Url) -> Result<Url> {
    let url = exact_https_url(value)?;
    anyhow::ensure!(
        url.path() == "/api/auth/logout/complete" && url.query().is_none(),
        "OIDC post-logout redirect must use the fixed Matrix completion path"
    );
    anyhow::ensure!(
        url.scheme() == login_redirect.scheme()
            && url.host_str() == login_redirect.host_str()
            && url.port_or_known_default() == login_redirect.port_or_known_default(),
        "OIDC post-logout redirect must use the Matrix login callback origin"
    );
    Ok(url)
}

fn valid_identifier(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn valid_subject(value: &str) -> bool {
    (1..=255).contains(&value.len())
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn valid_oidc_token(value: &str, maximum: usize) -> bool {
    (1..=maximum).contains(&value.len()) && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
}

fn valid_label(value: &str, maximum: usize) -> bool {
    (1..=maximum).contains(&value.len())
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn valid_opaque_value(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_authorization_code(value: &str) -> bool {
    valid_oidc_token(value, 1_024)
}

fn valid_pkce_challenge(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn valid_pkce_verifier(value: &str) -> bool {
    (43..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-'))
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |difference, (left, right)| {
                difference | (left ^ right)
            })
            == 0
}

fn now_seconds() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock predates Unix epoch")?
        .as_secs())
}

#[cfg(any(test, feature = "test-support"))]
pub fn provider_with_pinned_key(signing: &SigningKey) -> OidcProvider {
    let _ = rustls::crypto::ring::default_provider().install_default();
    OidcProvider {
        id: "cardea".to_owned(),
        display_name: "Cardea".to_owned(),
        button_label: "Continue with Cardea".to_owned(),
        issuer: "https://cardea.example".to_owned(),
        authorization_endpoint: url::Url::parse("https://cardea.example/oauth2/authorize").unwrap(),
        pushed_authorization_request_endpoint: None,
        token_endpoint: "https://cardea.example/oauth2/token".to_owned(),
        jwks_uri: None,
        end_session_endpoint: Some(
            url::Url::parse("https://cardea.example/oauth2/logout").unwrap(),
        ),
        post_logout_redirect_uri: Some(
            url::Url::parse("https://cowboy.example/api/auth/logout/complete").unwrap(),
        ),
        scopes: "openid".to_owned(),
        authorization_parameters: BTreeMap::new(),
        client_id: "cowboy-production".to_owned(),
        client_authentication: RuntimeClientAuthentication::ClientSecretPost(
            "not-used-by-this-test".to_owned(),
        ),
        id_token_verifier: IdTokenVerifier::PinnedEd25519 {
            key_id: "cardea-2026".to_owned(),
            verifying_key: signing.verifying_key().to_bytes(),
        },
        subject: "draven".to_owned(),
        account: "draven".to_owned(),
        admin_account: Some("draven".to_owned()),
        redirect_uri: "https://cowboy.example/api/auth/oidc/callback".to_owned(),
        http: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap(),
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn cardea_authorization_transport_is_closed_bounded_and_strict() {
        use axum::{Router, response::IntoResponse, routing::post};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let audience = format!("{origin}/oauth2/token");
        let app = Router::new()
            .route("/oauth2/token", post(move |axum::Form(form): axum::Form<std::collections::HashMap<String, String>>| {
                let audience = audience.clone();
                async move {
                    assert_eq!(form["grant_type"], "client_credentials");
                    assert!(!form.contains_key("client_secret"));
                    let parts: Vec<_> = form["client_assertion"].split('.').collect();
                    use base64::Engine as _;
                    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
                    let claims: serde_json::Value = serde_json::from_slice(&b64.decode(parts[1]).unwrap()).unwrap();
                    assert_eq!(claims["aud"], audience);
                    assert_eq!(claims["iss"], "cowboy-production");
                    let signature = ed25519_dalek::Signature::from_slice(&b64.decode(parts[2]).unwrap()).unwrap();
                    ed25519_dalek::SigningKey::from_bytes(&[7;32]).verifying_key().verify_strict(format!("{}.{}",parts[0],parts[1]).as_bytes(), &signature).unwrap();
                    axum::Json(serde_json::json!({"access_token":"private-service-token","token_type":"Bearer"}))
                }
            }))
            .route("/v2/operations", post(move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<serde_json::Value>| async move {
                assert_eq!(headers["authorization"], "Bearer private-service-token");
                match body["case"].as_str().unwrap() {
                    "ok" => (axum::http::StatusCode::OK, [("content-type", "application/json")], "{\"ok\":true}".to_string()).into_response(),
                    "duplicate" => (axum::http::StatusCode::OK, [("content-type", "application/json")], "{\"ok\":true,\"ok\":false}".to_string()).into_response(),
                    "large" => (axum::http::StatusCode::OK, [("content-type", "application/json")], "x".repeat(cardea_legacy::authorization::MAX_DOCUMENT_BYTES+1)).into_response(),
                    "redirect" => (axum::http::StatusCode::TEMPORARY_REDIRECT, [("location", "/leak")]).into_response(),
                    "unauthorized" => axum::http::StatusCode::UNAUTHORIZED.into_response(),
                    _ => unreachable!(),
                }
            }))
            .route("/leak", post(move || { let seen=seen.clone(); async move { seen.fetch_add(1, Ordering::SeqCst); "leaked" } }));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let provider = super::OidcProvider::cardea_device_fixture(&origin);
        assert_eq!(
            provider
                .cardea_authorization_post(false, &serde_json::json!({"case":"ok"}))
                .await
                .unwrap(),
            serde_json::json!({"ok":true})
        );
        for case in ["duplicate", "large", "redirect"] {
            assert!(
                provider
                    .cardea_authorization_post(false, &serde_json::json!({"case":case}))
                    .await
                    .is_err()
            );
        }
        let error = provider
            .cardea_authorization_post(false, &serde_json::json!({"case":"unauthorized"}))
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<cardea_authorization::Error>(),
            Some(&cardea_authorization::Error::AuthenticationRequired)
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "service credentials must not follow redirects"
        );
        server.abort();
    }
    use super::{
        IdTokenVerifier, NATIVE_CALLBACK_SCHEME, NativeHandoffs, OidcProvider, OidcTransactions,
        PushedAuthorizationResponse, RuntimeClientAuthentication, TRANSACTION_COOKIE,
        clear_transaction_cookie, read_protected_file,
    };
    use base64::Engine as _;
    use ed25519_dalek::{Signer as _, SigningKey};
    use std::collections::{BTreeMap, HashMap};
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    fn identity() -> super::VerifiedIdentity {
        super::VerifiedIdentity {
            issuer: "https://cardea.example".to_owned(),
            subject: "draven".to_owned(),
            session_id: Some("provider-session".to_owned()),
            issued_at: 1_000,
            authenticated_at: Some(999),
            authentication_context: None,
            authentication_methods: vec!["passkey".to_owned()],
        }
    }

    pub(super) use super::provider_with_pinned_key;

    #[tokio::test]
    async fn oidc_transition_redirects_only_between_exact_public_origins() {
        let key = SigningKey::from_bytes(&[9; 32]);
        for (configured, companion) in [
            (
                "https://cowboy.stormbird.xyz",
                "https://matrix.stormbird.xyz",
            ),
            (
                "https://matrix.stormbird.xyz",
                "https://cowboy.stormbird.xyz",
            ),
        ] {
            let mut provider = provider_with_pinned_key(&key);
            provider.redirect_uri = format!("{configured}/api/auth/oidc/callback");
            provider.post_logout_redirect_uri =
                Some(url::Url::parse(&format!("{configured}/api/auth/logout/complete")).unwrap());
            let same = provider.for_public_origin(configured);
            assert_eq!(same.redirect_uri, provider.redirect_uri);
            for untrusted in [
                "https://other.example",
                "http://matrix.stormbird.xyz",
                "https://matrix.stormbird.xyz:444",
                "https://matrix.stormbird.xyz.other.example",
            ] {
                assert_eq!(
                    provider.for_public_origin(untrusted).redirect_uri,
                    provider.redirect_uri
                );
            }
            let alternate = provider.for_public_origin(companion);
            let expected = format!("{companion}/api/auth/oidc/callback");
            assert_eq!(alternate.redirect_uri, expected);
            let logout = url::Url::parse(&alternate.rp_logout_location().unwrap()).unwrap();
            assert_eq!(
                logout
                    .query_pairs()
                    .find(|(name, _)| name == "post_logout_redirect_uri")
                    .unwrap()
                    .1,
                format!("{companion}/api/auth/logout/complete")
            );
            let transactions = OidcTransactions::default();
            let started = transactions
                .begin(
                    &alternate,
                    "127.0.0.1".parse().unwrap(),
                    super::AuthorizationTarget::Browser,
                )
                .await
                .unwrap();
            let parameters: HashMap<_, _> = url::Url::parse(&started.location)
                .unwrap()
                .query_pairs()
                .into_owned()
                .collect();
            assert_eq!(parameters["redirect_uri"], expected);
            let transaction = transactions
                .consume("cardea", &started.cookie_token, &parameters["state"])
                .unwrap();
            assert!(transaction.matches_redirect(&alternate));
            assert!(!transaction.matches_redirect(&provider));
            // Mismatched origin stops locally before any token exchange.
            assert!(
                provider
                    .exchange(&transaction, "fixture-code")
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("redirect URI changed")
            );
        }
        let provider = provider_with_pinned_key(&key);
        assert_eq!(
            provider
                .for_public_origin("https://matrix.stormbird.xyz")
                .redirect_uri,
            provider.redirect_uri
        );
    }

    #[test]
    fn oidc_native_handoff_accepts_only_known_matrix_and_cowboy_callback_schemes() {
        use super::NativeCallbackScheme;
        let handoffs = NativeHandoffs::default();
        let verifier = "v".repeat(64);
        let challenge = super::pkce_challenge(&verifier).unwrap();
        for scheme in [
            "xyz.stormbird.cowboy",
            "xyz.stormbird.matrix",
            "xyz.stormbird.cowboy.manager",
            "xyz.stormbird.matrix.manager",
        ] {
            let callback_scheme = NativeCallbackScheme::parse(scheme).unwrap();
            let started = handoffs
                .issue_for_callback("cardea", "user", &challenge, &identity(), callback_scheme)
                .unwrap();
            let location = url::Url::parse(&started.location).unwrap();
            assert_eq!(location.scheme(), scheme);
            assert_eq!(location.host_str(), Some("auth"));
            assert_eq!(location.path(), "/callback");
            assert_eq!(
                callback_scheme.error_location(),
                format!("{scheme}://auth/callback?error=authorization_failed")
            );
            let code = location
                .query_pairs()
                .find(|(name, _)| name == "code")
                .unwrap()
                .1
                .into_owned();
            assert_eq!(
                handoffs.consume("cardea", &code, &verifier).unwrap().0,
                "user"
            );
            assert!(handoffs.consume("cardea", &code, &verifier).is_err());
        }
        assert_eq!(
            NativeCallbackScheme::default().as_str(),
            NATIVE_CALLBACK_SCHEME
        );
        for invalid in [
            "https",
            "xyz.stormbird.matrix://auth/callback",
            "xyz.stormbird.matrix.evil",
            "xyz.stormbird.cowboy.other",
            "",
        ] {
            assert!(NativeCallbackScheme::parse(invalid).is_none());
        }
    }

    #[test]
    fn cardea_identity_rejects_audience_subject_binding_and_deadline_mismatch() {
        let public = crate::client_auth::public_key_to_base64(&SigningKey::from_bytes(&[8; 32]));
        let mut value = serde_json::json!({
            "schema":"dravengarden.cardea.device-identity/v1", "subject_id":"draven",
            "client_id":"cowboy-production", "grant_id":"01234567-89ab-4cde-8fab-0123456789ab",
            "public_key":public,"grant_public_key":public,"generation":0,
            "authenticated_at":1000,"expires_at":1300,"grant_expires_at":31537000,
        });
        let identity: super::CardeaDeviceIdentity = serde_json::from_value(value.clone()).unwrap();
        assert!(
            identity
                .validate("cowboy-production", "draven", &public, 1001)
                .is_ok()
        );
        assert!(
            identity
                .validate("other-client", "draven", &public, 1001)
                .is_err()
        );
        assert!(
            identity
                .validate("cowboy-production", "other-subject", &public, 1001)
                .is_err()
        );
        assert!(
            identity
                .validate("cowboy-production", "draven", "wrong-key", 1001)
                .is_err()
        );
        assert!(
            identity
                .validate("cowboy-production", "draven", &public, 1300)
                .is_err()
        );
        value["expires_at"] = serde_json::json!(2000);
        let expanded: super::CardeaDeviceIdentity = serde_json::from_value(value).unwrap();
        assert!(
            expanded
                .validate("cowboy-production", "draven", &public, 1001)
                .is_err()
        );
        let other = provider_with_pinned_key(&SigningKey::from_bytes(&[8; 32]));
        assert!(other.cardea_device_configuration().is_err()); // Client secret is not accepted.
    }

    fn sign_logout_token(signing: &SigningKey, claims: serde_json::Value) -> String {
        let header = super::encode_json(&serde_json::json!({
            "alg": "EdDSA",
            "kid": "cardea-2026",
            "typ": "logout+jwt",
        }))
        .unwrap();
        let claims = super::encode_json(&claims).unwrap();
        let input = format!("{header}.{claims}");
        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(signing.sign(input.as_bytes()).to_bytes());
        format!("{input}.{signature}")
    }

    #[test]
    fn transaction_cookie_is_callback_scoped() {
        let cleared = clear_transaction_cookie(true);
        assert!(cleared.starts_with(&format!("{TRANSACTION_COOKIE}=;")));
        assert!(cleared.contains("Path=/api/auth"));
        assert!(cleared.contains("SameSite=Lax"));
        assert!(cleared.contains("Secure"));
    }

    #[test]
    fn form_post_transaction_cookie_is_cross_site_and_secure() {
        let cookie = super::transaction_cookie(&"a".repeat(64), true, true);
        assert!(cookie.contains("SameSite=None"));
        assert!(cookie.contains("Secure"));
        let ordinary = super::transaction_cookie(&"a".repeat(64), true, false);
        assert!(ordinary.contains("SameSite=Lax"));
    }

    #[tokio::test]
    async fn backchannel_logout_requires_signed_exact_event_without_nonce() {
        let signing = SigningKey::from_bytes(&[12; 32]);
        let provider = provider_with_pinned_key(&signing);
        let claims = serde_json::json!({
            "iss": "https://cardea.example",
            "aud": "cowboy-production",
            "iat": 1_000,
            "exp": 1_300,
            "jti": "logout-0001",
            "sub": "draven",
            "sid": "provider-session",
            "events": {
                "http://schemas.openid.net/event/backchannel-logout": {}
            },
        });
        let verified = provider
            .verify_logout_token(&sign_logout_token(&signing, claims.clone()), 1_100)
            .await
            .expect("valid signed logout token");
        assert_eq!(verified.issuer, "https://cardea.example");
        assert_eq!(verified.subject.as_deref(), Some("draven"));
        assert_eq!(verified.session_id.as_deref(), Some("provider-session"));
        assert_eq!(verified.token_id, "logout-0001");

        for invalid in [
            serde_json::json!({
                "iss": "https://cardea.example",
                "aud": "another-client",
                "iat": 1_000,
                "exp": 1_300,
                "jti": "logout-wrong-aud",
                "sub": "draven",
                "events": {"http://schemas.openid.net/event/backchannel-logout": {}},
            }),
            serde_json::json!({
                "iss": "https://cardea.example",
                "aud": "cowboy-production",
                "iat": 1_000,
                "exp": 1_300,
                "jti": "logout-with-nonce",
                "sub": "draven",
                "nonce": "forbidden",
                "events": {"http://schemas.openid.net/event/backchannel-logout": {}},
            }),
            serde_json::json!({
                "iss": "https://cardea.example",
                "aud": "cowboy-production",
                "iat": 1_000,
                "exp": 1_300,
                "jti": "logout-no-event",
                "sub": "draven",
                "events": {},
            }),
            serde_json::json!({
                "iss": "https://cardea.example",
                "aud": "cowboy-production",
                "iat": 1_000,
                "exp": 1_300,
                "jti": "logout-nonempty-event",
                "sub": "draven",
                "events": {
                    "http://schemas.openid.net/event/backchannel-logout": {"unexpected": true}
                },
            }),
            serde_json::json!({
                "iss": "https://cardea.example",
                "aud": "cowboy-production",
                "iat": 1_200,
                "exp": 1_100,
                "jti": "logout-invalid-lifetime",
                "sub": "draven",
                "events": {"http://schemas.openid.net/event/backchannel-logout": {}},
            }),
        ] {
            assert!(
                provider
                    .verify_logout_token(&sign_logout_token(&signing, invalid), 1_100)
                    .await
                    .is_none()
            );
        }

        let location = url::Url::parse(&provider.rp_logout_location().unwrap()).unwrap();
        let query = location
            .query_pairs()
            .into_owned()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            query.get("client_id").map(String::as_str),
            Some("cowboy-production")
        );
        assert_eq!(
            query.get("post_logout_redirect_uri").map(String::as_str),
            Some("https://cowboy.example/api/auth/logout/complete")
        );

        let login_redirect =
            url::Url::parse("https://cowboy.example/api/auth/oidc/callback").unwrap();
        assert!(
            super::validate_post_logout_redirect_uri(
                "https://cowboy.example/api/auth/logout/complete",
                &login_redirect,
            )
            .is_ok()
        );
        assert!(
            super::validate_post_logout_redirect_uri(
                "https://another.example/api/auth/logout/complete",
                &login_redirect,
            )
            .is_err()
        );
    }

    #[test]
    fn pushed_authorization_is_signed_and_browser_url_contains_only_request_uri() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let par_endpoint = "https://cardea.example/oauth2/par".to_owned();
        let signing = SigningKey::from_bytes(&[7; 32]);
        let provider = OidcProvider {
            id: "cardea".to_owned(),
            display_name: "Cardea".to_owned(),
            button_label: "Continue with Cardea".to_owned(),
            issuer: "https://cardea.example".to_owned(),
            authorization_endpoint: url::Url::parse("https://cardea.example/oauth2/authorize")
                .unwrap(),
            pushed_authorization_request_endpoint: Some(par_endpoint.clone()),
            token_endpoint: "https://cardea.example/oauth2/token".to_owned(),
            jwks_uri: None,
            end_session_endpoint: None,
            post_logout_redirect_uri: None,
            scopes: "openid".to_owned(),
            authorization_parameters: BTreeMap::from([(
                "approval_mode".to_owned(),
                "manual".to_owned(),
            )]),
            client_id: "cowboy-production".to_owned(),
            client_authentication: RuntimeClientAuthentication::PrivateKeyJwtEd25519 {
                key_id: "cowboy-2026".to_owned(),
                signing_seed: signing.to_bytes(),
            },
            id_token_verifier: IdTokenVerifier::PinnedEd25519 {
                key_id: "cardea-2026".to_owned(),
                verifying_key: signing.verifying_key().to_bytes(),
            },
            subject: "draven".to_owned(),
            account: "draven".to_owned(),
            admin_account: Some("draven".to_owned()),
            redirect_uri: "https://cowboy.example/api/auth/oidc/callback".to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        };

        let mut form =
            provider.authorization_parameters(&"s".repeat(64), &"n".repeat(64), &"c".repeat(43));
        provider
            .append_client_authentication(&mut form, &par_endpoint, 1_000)
            .unwrap();
        let form: HashMap<_, _> = form.into_iter().collect();
        let expected_request_uri = format!("urn:ietf:params:oauth:request_uri:{}", "r".repeat(43));
        let location = provider
            .pushed_authorization_location(PushedAuthorizationResponse {
                request_uri: expected_request_uri.clone(),
                expires_in: 300,
            })
            .unwrap();
        let location = url::Url::parse(&location).unwrap();
        let query: HashMap<_, _> = location.query_pairs().into_owned().collect();
        let expected_code_challenge = "c".repeat(43);
        assert_eq!(query.len(), 2);
        assert_eq!(
            query.get("client_id").map(String::as_str),
            Some("cowboy-production")
        );
        assert_eq!(
            query.get("request_uri").map(String::as_str),
            Some(expected_request_uri.as_str())
        );

        assert_eq!(
            form.get("approval_mode").map(String::as_str),
            Some("manual")
        );
        assert_eq!(
            form.get("code_challenge").map(String::as_str),
            Some(expected_code_challenge.as_str())
        );
        assert!(!form.contains_key("client_secret"));
        let assertion = form.get("client_assertion").unwrap();
        let claims = assertion.split('.').nth(1).unwrap();
        let claims: serde_json::Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(claims)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(claims["aud"], par_endpoint);
        assert_eq!(claims["iss"], "cowboy-production");
        assert_eq!(claims["sub"], "cowboy-production");
    }

    #[test]
    fn generic_oidc_values_accept_opaque_provider_syntax_but_not_controls() {
        assert!(super::valid_authorization_code(
            "4/0AVMBsJg.example~opaque-code"
        ));
        assert!(super::valid_oidc_token(
            "client:https://tenant.example/application",
            255
        ));
        assert!(!super::valid_authorization_code("code\nheader"));
        assert!(!super::valid_oidc_token("client id", 255));
    }

    #[test]
    fn missing_transaction_fails_closed() {
        assert!(
            OidcTransactions::default()
                .consume("cardea", &"a".repeat(64), &"b".repeat(64))
                .is_err()
        );
    }

    #[test]
    fn native_handoff_is_fixed_single_use_pkce() {
        let handoffs = NativeHandoffs::default();
        let verifier = "a".repeat(64);
        let challenge = super::pkce_challenge(&verifier).unwrap();
        let started = handoffs
            .issue("cardea", &"b".repeat(32), &challenge, &identity())
            .unwrap();
        let callback = url::Url::parse(&started.location).unwrap();
        assert_eq!(callback.scheme(), NATIVE_CALLBACK_SCHEME);
        assert_eq!(callback.host_str(), Some("auth"));
        assert_eq!(callback.path(), "/callback");
        let code = callback
            .query_pairs()
            .find(|(name, _)| name == "code")
            .map(|(_, value)| value.into_owned())
            .unwrap();
        assert_eq!(
            handoffs.consume("cardea", &code, &verifier).unwrap(),
            ("b".repeat(32), identity())
        );
        assert!(handoffs.consume("cardea", &code, &verifier).is_err());
    }

    #[test]
    fn native_handoff_wrong_verifier_fails_closed_and_consumes_code() {
        let handoffs = NativeHandoffs::default();
        let verifier = "a".repeat(64);
        let challenge = super::pkce_challenge(&verifier).unwrap();
        let started = handoffs
            .issue("cardea", &"b".repeat(32), &challenge, &identity())
            .unwrap();
        let callback = url::Url::parse(&started.location).unwrap();
        let code = callback
            .query_pairs()
            .find(|(name, _)| name == "code")
            .map(|(_, value)| value.into_owned())
            .unwrap();
        assert!(handoffs.consume("cardea", &code, &"c".repeat(64)).is_err());
        assert!(handoffs.consume("cardea", &code, &verifier).is_err());
    }

    #[test]
    fn browser_handoff_is_pending_then_ready_and_single_use() {
        let handoffs = NativeHandoffs::default();
        let verifier = "v".repeat(64);
        let handoff_token = "h".repeat(64);
        let code_challenge = super::pkce_challenge(&verifier).unwrap();
        let handoff_challenge = super::pkce_challenge(&handoff_token).unwrap();
        handoffs
            .begin_browser("cardea", &code_challenge, &handoff_challenge)
            .unwrap();
        assert_eq!(
            handoffs
                .poll_browser("cardea", &handoff_token, &verifier)
                .unwrap(),
            super::BrowserHandoffPoll::Pending
        );
        handoffs
            .complete_browser("cardea", &handoff_challenge, &"b".repeat(32), &identity())
            .unwrap();
        assert_eq!(
            handoffs
                .poll_browser("cardea", &handoff_token, &verifier)
                .unwrap(),
            super::BrowserHandoffPoll::Ready {
                user_id: "b".repeat(32),
                identity: identity(),
            }
        );
        assert!(
            handoffs
                .poll_browser("cardea", &handoff_token, &verifier)
                .is_err()
        );
    }

    #[tokio::test]
    async fn browser_handoff_pushes_only_bound_state_changes() {
        let handoffs = NativeHandoffs::default();
        let verifier = "v".repeat(64);
        let handoff_token = "h".repeat(64);
        let code_challenge = super::pkce_challenge(&verifier).unwrap();
        let handoff_challenge = super::pkce_challenge(&handoff_token).unwrap();
        handoffs
            .begin_browser("cardea", &code_challenge, &handoff_challenge)
            .unwrap();
        assert!(
            handoffs
                .subscribe_browser("cardea", &handoff_token, &"w".repeat(64))
                .is_err()
        );
        let mut events = handoffs
            .subscribe_browser("cardea", &handoff_token, &verifier)
            .unwrap();
        assert_eq!(
            *events.borrow_and_update(),
            super::BrowserHandoffEvent::Pending
        );
        handoffs
            .complete_browser("cardea", &handoff_challenge, &"b".repeat(32), &identity())
            .unwrap();
        events.changed().await.unwrap();
        assert_eq!(
            *events.borrow_and_update(),
            super::BrowserHandoffEvent::Ready
        );
        assert_eq!(
            handoffs
                .poll_browser("cardea", &handoff_token, &verifier)
                .unwrap(),
            super::BrowserHandoffPoll::Ready {
                user_id: "b".repeat(32),
                identity: identity(),
            }
        );
    }

    #[test]
    fn browser_handoff_wrong_verifier_fails_closed() {
        let handoffs = NativeHandoffs::default();
        let verifier = "v".repeat(64);
        let handoff_token = "h".repeat(64);
        let code_challenge = super::pkce_challenge(&verifier).unwrap();
        let handoff_challenge = super::pkce_challenge(&handoff_token).unwrap();
        handoffs
            .begin_browser("cardea", &code_challenge, &handoff_challenge)
            .unwrap();
        handoffs
            .complete_browser("cardea", &handoff_challenge, &"b".repeat(32), &identity())
            .unwrap();
        assert!(
            handoffs
                .poll_browser("cardea", &handoff_token, &"w".repeat(64))
                .is_err()
        );
        assert!(
            handoffs
                .poll_browser("cardea", &handoff_token, &verifier)
                .is_err()
        );
    }

    #[test]
    fn browser_handoff_reports_authorization_failure_once() {
        let handoffs = NativeHandoffs::default();
        let verifier = "v".repeat(64);
        let handoff_token = "h".repeat(64);
        let code_challenge = super::pkce_challenge(&verifier).unwrap();
        let handoff_challenge = super::pkce_challenge(&handoff_token).unwrap();
        handoffs
            .begin_browser("cardea", &code_challenge, &handoff_challenge)
            .unwrap();
        handoffs.fail_browser("cardea", &handoff_challenge).unwrap();
        assert_eq!(
            handoffs
                .poll_browser("cardea", &handoff_token, &verifier)
                .unwrap(),
            super::BrowserHandoffPoll::Failed
        );
        assert!(
            handoffs
                .poll_browser("cardea", &handoff_token, &verifier)
                .is_err()
        );
    }

    #[test]
    fn browser_handoff_cancel_requires_both_proofs_and_is_single_use() {
        let handoffs = NativeHandoffs::default();
        let verifier = "v".repeat(64);
        let handoff_token = "h".repeat(64);
        let code_challenge = super::pkce_challenge(&verifier).unwrap();
        let handoff_challenge = super::pkce_challenge(&handoff_token).unwrap();
        handoffs
            .begin_browser("cardea", &code_challenge, &handoff_challenge)
            .unwrap();
        handoffs
            .cancel_browser("cardea", &handoff_token, &verifier)
            .unwrap();
        assert!(
            handoffs
                .poll_browser("cardea", &handoff_token, &verifier)
                .is_err()
        );

        handoffs
            .begin_browser("cardea", &code_challenge, &handoff_challenge)
            .unwrap();
        assert!(
            handoffs
                .cancel_browser("cardea", &handoff_token, &"w".repeat(64))
                .is_err()
        );
        assert!(
            handoffs
                .cancel_browser("cardea", &handoff_token, &verifier)
                .is_err()
        );
    }

    #[test]
    fn oidc_trust_files_must_be_private_regular_files_without_symlinks() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-oidc-files-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("provider.json");
        std::fs::write(&file, b"{}").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_protected_file(&file).is_err());

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_protected_file(&file).unwrap(), b"{}");
        let link = root.join("provider-link.json");
        symlink(&file, &link).unwrap();
        assert!(read_protected_file(&link).is_err());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn id_token_verification_pins_signature_and_exact_claims() {
        let signing = SigningKey::from_bytes(&[7; 32]);
        let nonce = "a".repeat(64);
        let header = super::encode_json(&serde_json::json!({
            "alg": "EdDSA",
            "kid": "cardea-2026",
            "typ": "JWT",
        }))
        .unwrap();
        let claims = super::encode_json(&serde_json::json!({
            "iss": "https://cardea.example",
            "sub": "draven",
            "aud": "cowboy-production",
            "nonce": nonce,
            "iat": 1_000,
            "exp": 1_300,
            "auth_time": 900,
            "acr": "urn:cardea:assurance:manual-approval",
            "amr": ["pwd", "hwk"],
        }))
        .unwrap();
        let input = format!("{header}.{claims}");
        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(signing.sign(input.as_bytes()).to_bytes());
        let token = format!("{input}.{signature}");

        let identity = super::verify_id_token(
            &token,
            signing.verifying_key().as_bytes(),
            "cardea-2026",
            "https://cardea.example",
            "cowboy-production",
            &"a".repeat(64),
            1_100,
        )
        .unwrap();
        assert_eq!(identity.issuer, "https://cardea.example");
        assert_eq!(identity.subject, "draven");
        assert_eq!(identity.issued_at, 1_000);
        assert_eq!(identity.authenticated_at, Some(900));
        assert_eq!(
            identity.authentication_context.as_deref(),
            Some("urn:cardea:assurance:manual-approval")
        );
        assert_eq!(
            identity.authentication_methods,
            vec!["pwd".to_owned(), "hwk".to_owned()]
        );
        assert!(
            super::verify_id_token(
                &token,
                signing.verifying_key().as_bytes(),
                "cardea-2026",
                "https://cardea.example",
                "other-client",
                &"a".repeat(64),
                1_100,
            )
            .is_none()
        );

        let mut tampered = token.into_bytes();
        let last = tampered.last_mut().unwrap();
        *last = if *last == b'A' { b'B' } else { b'A' };
        assert!(
            super::verify_id_token(
                std::str::from_utf8(&tampered).unwrap(),
                signing.verifying_key().as_bytes(),
                "cardea-2026",
                "https://cardea.example",
                "cowboy-production",
                &"a".repeat(64),
                1_100,
            )
            .is_none()
        );
    }

    #[test]
    fn oidc_id_token_accepts_standard_extra_claims_and_requires_azp_for_multiple_audiences() {
        let signing = SigningKey::from_bytes(&[9; 32]);
        let header = super::encode_json(&serde_json::json!({
            "alg": "EdDSA",
            "kid": "cardea-2026",
        }))
        .unwrap();
        let claims = super::encode_json(&serde_json::json!({
            "iss": "https://cardea.example",
            "sub": "opaque-subject:with/provider-format",
            "aud": ["cowboy-production", "another-audience"],
            "azp": "cowboy-production",
            "nonce": "a".repeat(64),
            "iat": 1_000,
            "exp": 1_300,
            "email": "presentation-only@example.test",
            "email_verified": true,
        }))
        .unwrap();
        let input = format!("{header}.{claims}");
        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(signing.sign(input.as_bytes()).to_bytes());
        let token = format!("{input}.{signature}");
        let identity = super::verify_id_token(
            &token,
            signing.verifying_key().as_bytes(),
            "cardea-2026",
            "https://cardea.example",
            "cowboy-production",
            &"a".repeat(64),
            1_100,
        )
        .unwrap();
        assert_eq!(identity.authenticated_at, None);
        assert_eq!(identity.authentication_context, None);
        assert!(identity.authentication_methods.is_empty());

        let claims_without_azp = super::encode_json(&serde_json::json!({
            "iss": "https://cardea.example",
            "sub": "opaque-subject",
            "aud": ["cowboy-production", "another-audience"],
            "nonce": "a".repeat(64),
            "iat": 1_000,
            "exp": 1_300,
        }))
        .unwrap();
        let input = format!("{header}.{claims_without_azp}");
        let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(signing.sign(input.as_bytes()).to_bytes());
        assert!(
            super::verify_id_token(
                &format!("{input}.{signature}"),
                signing.verifying_key().as_bytes(),
                "cardea-2026",
                "https://cardea.example",
                "cowboy-production",
                &"a".repeat(64),
                1_100,
            )
            .is_none()
        );
    }

    #[test]
    fn oidc_id_token_rejects_ambiguous_or_unbounded_assurance_claims() {
        let signing = SigningKey::from_bytes(&[10; 32]);
        let header = super::encode_json(&serde_json::json!({
            "alg": "EdDSA",
            "kid": "cardea-2026",
        }))
        .unwrap();
        let sign = |claims| {
            let claims = super::encode_json(&claims).unwrap();
            let input = format!("{header}.{claims}");
            let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(signing.sign(input.as_bytes()).to_bytes());
            format!("{input}.{signature}")
        };
        let verify = |token: &str| {
            super::verify_id_token(
                token,
                signing.verifying_key().as_bytes(),
                "cardea-2026",
                "https://cardea.example",
                "cowboy-production",
                &"a".repeat(64),
                1_100,
            )
        };

        let duplicate_methods = sign(serde_json::json!({
            "iss": "https://cardea.example",
            "sub": "draven",
            "aud": "cowboy-production",
            "nonce": "a".repeat(64),
            "iat": 1_000,
            "exp": 1_300,
            "amr": ["pwd", "pwd"],
        }));
        assert!(verify(&duplicate_methods).is_none());

        let oversized_context = sign(serde_json::json!({
            "iss": "https://cardea.example",
            "sub": "draven",
            "aud": "cowboy-production",
            "nonce": "a".repeat(64),
            "iat": 1_000,
            "exp": 1_300,
            "acr": "x".repeat(super::MAX_AUTHENTICATION_CONTEXT_BYTES + 1),
        }));
        assert!(verify(&oversized_context).is_none());

        let too_many_methods = sign(serde_json::json!({
            "iss": "https://cardea.example",
            "sub": "draven",
            "aud": "cowboy-production",
            "nonce": "a".repeat(64),
            "iat": 1_000,
            "exp": 1_300,
            "amr": (0..=super::MAX_AUTHENTICATION_METHODS)
                .map(|index| format!("method-{index}"))
                .collect::<Vec<_>>(),
        }));
        assert!(verify(&too_many_methods).is_none());
    }

    #[test]
    fn jwks_selection_rejects_duplicate_or_non_signing_keys() {
        let valid: super::JsonWebKeySet = serde_json::from_value(serde_json::json!({
            "keys": [{
                "kty": "RSA",
                "kid": "key-1",
                "alg": "RS256",
                "use": "sig",
                "key_ops": ["verify"],
                "n": "AQAB",
                "e": "AQAB"
            }]
        }))
        .unwrap();
        assert!(valid.signing_key("key-1", "RS256").is_some());

        let duplicate: super::JsonWebKeySet = serde_json::from_value(serde_json::json!({
            "keys": [
                {"kty": "RSA", "kid": "key-1", "alg": "RS256"},
                {"kty": "RSA", "kid": "key-1", "alg": "RS256"}
            ]
        }))
        .unwrap();
        assert!(duplicate.signing_key("key-1", "RS256").is_none());

        let encryption: super::JsonWebKeySet = serde_json::from_value(serde_json::json!({
            "keys": [{"kty": "RSA", "kid": "key-1", "use": "enc"}]
        }))
        .unwrap();
        assert!(encryption.signing_key("key-1", "RS256").is_none());
    }

    #[test]
    fn better_auth_example_loads_with_strict_ed25519_profile() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use std::os::unix::fs::PermissionsExt as _;
        use std::path::Path;

        let root = std::env::temp_dir().join(format!("cowboy-better-auth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let signing = SigningKey::from_bytes(&[19; 32]);
        let key_path = root.join("better-auth-client.jwk");
        std::fs::write(
            &key_path,
            serde_json::to_vec(&serde_json::json!({
                "kty": "OKP",
                "crv": "Ed25519",
                "x": URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes()),
                "d": URL_SAFE_NO_PAD.encode(signing.to_bytes()),
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let example_dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/authentication/better-auth");
        let contract: super::AuthenticationProviderContract = serde_json::from_slice(
            &std::fs::read(example_dir.join("authentication.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(contract.schema_version, 2);
        assert_eq!(contract.id, "better-auth");
        let super::AuthenticationProtocol::OpenIdConnect(protocol) = &contract.protocol else {
            panic!("expected open_id_connect protocol");
        };
        assert_eq!(
            protocol.client_authentication_methods,
            vec![super::OidcClientAuthenticationMethod::PrivateKeyJwtEd25519]
        );
        assert_eq!(
            protocol.id_token_signing_algorithms,
            vec![super::OidcIdTokenAlgorithm::EdDSA]
        );
        assert_eq!(protocol.scopes, vec!["openid"]);
        assert_eq!(
            protocol
                .authorization_parameters
                .get("max_age")
                .map(String::as_str),
            Some("0")
        );
        assert!(protocol.pushed_authorization_request_endpoint.is_none());

        let runtime: super::OidcProviderRuntimeDocument =
            serde_json::from_value(serde_json::json!({
                "client_id": "cowboy-production",
                "redirect_uri": "https://cowboy.example/api/auth/providers/better-auth/callback",
                "post_logout_redirect_uri": "https://cowboy.example/api/auth/logout/complete",
                "subject": "ba_user_01",
                "account": "owner",
                "client_authentication": {
                    "method": "private_key_jwt_ed25519",
                    "key_id": "cowboy-ed25519-2026-01",
                    "private_key_file": key_path,
                }
            }))
            .unwrap();
        let provider = super::OidcProvider::load_plugin(&contract, runtime).unwrap();
        assert_eq!(provider.id(), "better-auth");
        assert_eq!(provider.issuer(), "https://auth.example.com/api/auth");
        assert!(provider.matches_issuer("https://auth.example.com/api/auth"));
        assert!(!provider.matches_issuer("https://evil.example.com/api/auth"));
        assert_eq!(
            provider.callback_path(),
            "/api/auth/providers/better-auth/callback"
        );
        assert!(provider.admin_account().is_none());
        let logout = provider.rp_logout_location().unwrap();
        assert!(logout.starts_with("https://auth.example.com/api/auth/oauth2/end-session?"));
        assert!(logout.contains("client_id=cowboy-production"));
        assert!(logout.contains("post_logout_redirect_uri="));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn transaction_cookie_for_path_isolates_providers() {
        let token = "b".repeat(64);
        let cardea =
            super::transaction_cookie_for_path(&token, "/api/auth/oidc/callback", true, false);
        let better_auth = super::transaction_cookie_for_path(
            &token,
            "/api/auth/providers/better-auth/callback",
            true,
            false,
        );
        assert!(cardea.contains("Path=/api/auth/oidc/callback;"));
        assert!(better_auth.contains("Path=/api/auth/providers/better-auth/callback;"));
        let cleared_form = super::clear_transaction_cookie_for_path(
            "/api/auth/providers/apple/callback",
            true,
            true,
        );
        assert!(cleared_form.contains("Path=/api/auth/providers/apple/callback;"));
        assert!(cleared_form.contains("SameSite=None"));
        assert!(cleared_form.contains("Max-Age=0"));
    }

    #[test]
    fn backchannel_revocation_cancels_pending_handoffs_and_respects_subject_cutoff() {
        let handoffs = super::NativeHandoffs::default();
        let verifier = "v".repeat(64);
        let challenge = super::pkce_challenge(&verifier).unwrap();
        let handoff_token = "h".repeat(64);
        let handoff_challenge = super::pkce_challenge(&handoff_token).unwrap();

        let identity = super::VerifiedIdentity {
            issuer: "https://auth.example.com/api/auth".to_owned(),
            subject: "ba_user_01".to_owned(),
            session_id: Some("sid-1".to_owned()),
            issued_at: 2_000,
            authenticated_at: Some(1_995),
            authentication_context: None,
            authentication_methods: vec![],
        };

        let mac = handoffs
            .issue("better-auth", "user-1", &challenge, &identity)
            .unwrap();
        let mac_code = super::Url::parse(&mac.location)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "code")
            .unwrap()
            .1
            .into_owned();
        handoffs
            .begin_browser("better-auth", &challenge, &handoff_challenge)
            .unwrap();
        let events = handoffs
            .subscribe_browser("better-auth", &handoff_token, &verifier)
            .unwrap();
        handoffs
            .complete_browser("better-auth", &handoff_challenge, "user-1", &identity)
            .unwrap();
        assert_eq!(*events.borrow(), super::BrowserHandoffEvent::Ready);

        // Revoking a different sid does not touch sid-1.
        handoffs.record_backchannel_logout(
            "better-auth",
            "https://auth.example.com/api/auth",
            Some("ba_user_01"),
            Some("sid-other"),
            2_010,
        );
        assert!(!handoffs.is_identity_revoked("better-auth", &identity));

        // Revoking sid-1 invalidates both pending macOS and browser-shell handoffs.
        handoffs.record_backchannel_logout(
            "better-auth",
            "https://auth.example.com/api/auth",
            Some("ba_user_01"),
            Some("sid-1"),
            2_010,
        );
        assert!(handoffs.is_identity_revoked("better-auth", &identity));
        assert_eq!(*events.borrow(), super::BrowserHandoffEvent::Failed);
        assert!(
            handoffs
                .consume("better-auth", &mac_code, &verifier)
                .is_err()
        );
        assert_eq!(
            handoffs
                .poll_browser("better-auth", &handoff_token, &verifier)
                .unwrap(),
            super::BrowserHandoffPoll::Failed
        );

        // Subject-wide logout revokes identities issued at or before cutoff, not newer ones.
        handoffs.record_backchannel_logout(
            "better-auth",
            "https://auth.example.com/api/auth",
            Some("ba_user_01"),
            None,
            3_000,
        );
        let stale_identity = super::VerifiedIdentity {
            session_id: Some("sid-2".to_owned()),
            issued_at: 3_000,
            ..identity.clone()
        };
        let fresh_identity = super::VerifiedIdentity {
            session_id: Some("sid-3".to_owned()),
            issued_at: 3_001,
            ..identity
        };
        assert!(handoffs.is_identity_revoked("better-auth", &stale_identity));
        assert!(!handoffs.is_identity_revoked("better-auth", &fresh_identity));
    }

    #[tokio::test]
    async fn read_bounded_bytes_rejects_oversized_chunked_response() {
        use tokio::io::AsyncWriteExt as _;

        let _ = rustls::crypto::ring::default_provider().install_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0_u8; 512];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut buf).await;
            let header = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n";
            socket.write_all(header.as_bytes()).await.unwrap();
            let chunk = vec![b'a'; 64];
            for _ in 0..4 {
                if socket
                    .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                    .await
                    .is_err()
                {
                    return;
                }
                if socket.write_all(&chunk).await.is_err() {
                    return;
                }
                if socket.write_all(b"\r\n").await.is_err() {
                    return;
                }
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        });

        let client = reqwest::Client::new();
        let response = client.get(format!("http://{addr}/")).send().await.unwrap();
        let err = super::read_bounded_bytes(response, 128, "chunked fixture")
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("too large"), "got: {err:#}");
        server.await.unwrap();
    }

    #[test]
    fn max_age_enforcement_requires_fresh_auth_time_and_rejects_invalid_config() {
        let base_identity = super::VerifiedIdentity {
            issuer: "https://auth.example.com/api/auth".to_owned(),
            subject: "ba_user_01".to_owned(),
            session_id: Some("sid-1".to_owned()),
            issued_at: 2_000,
            authenticated_at: None,
            authentication_context: None,
            authentication_methods: vec![],
        };
        assert!(super::enforce_max_age(&base_identity, 0, 2_000).is_err());

        let stale = super::VerifiedIdentity {
            authenticated_at: Some(1_939),
            ..base_identity.clone()
        };
        assert!(super::enforce_max_age(&stale, 0, 2_000).is_err());

        let fresh = super::VerifiedIdentity {
            authenticated_at: Some(1_940),
            ..base_identity.clone()
        };
        assert!(super::enforce_max_age(&fresh, 0, 2_000).is_ok());

        let within_max_age = super::VerifiedIdentity {
            authenticated_at: Some(1_640),
            ..base_identity
        };
        assert!(super::enforce_max_age(&within_max_age, 300, 2_000).is_ok());
    }
}
