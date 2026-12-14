use super::*;

pub const PASSKEY_COOKIE_HOST: &str = "__Host-cowboy_cardea_passkey";
pub const PASSKEY_COOKIE_PLAIN: &str = "cowboy_cardea_passkey";
const CONSUMER_PASSKEY_OPTIONS_SCHEMA: &str = "dravengarden.cardea.consumer-passkey-options/v1";
const CONSUMER_PASSKEY_RESULT_SCHEMA: &str = "dravengarden.cardea.consumer-passkey-result/v1";
const CONSUMER_SESSION_POLICY_SCHEMA: &str = "dravengarden.cardea.consumer-session-policy/v1";
const MAX_PASSKEY_RESPONSE_BYTES: usize = 16 * 1_024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardeaDeviceIdentity {
    schema: String,
    subject_id: String,
    client_id: String,
    pub grant_id: String,
    pub public_key: String,
    grant_public_key: String,
    generation: u64,
    authenticated_at: u64,
    pub expires_at: u64,
    grant_expires_at: u64,
}

impl CardeaDeviceIdentity {
    pub(super) fn validate(&self, client: &str, subject: &str, key: &str, now: u64) -> Result<()> {
        anyhow::ensure!(
            self.schema == "dravengarden.cardea.device-identity/v1"
                && self.client_id == client
                && self.subject_id == subject
                && self.public_key == key
                && self.grant_id.len() == 36
                && self.grant_id.bytes().enumerate().all(
                    |(i, b)| if [8, 13, 18, 23].contains(&i) {
                        b == b'-'
                    } else {
                        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                    }
                )
                && self.authenticated_at > 0
                && self.authenticated_at <= now.saturating_add(60)
                && self.expires_at > now
                && self.expires_at <= now.saturating_add(360)
                && self.expires_at <= self.grant_expires_at
                && self.grant_expires_at <= self.authenticated_at.saturating_add(365 * 86400),
            "invalid Cardea device identity"
        );
        crate::client_auth::decode_public_key(&self.grant_public_key)?;
        let _ = self.generation;
        Ok(())
    }
}

pub(super) async fn bounded_device_json(
    mut response: reqwest::Response,
) -> Result<serde_json::Value> {
    anyhow::ensure!(
        response.status().is_success()
            && response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(';').next() == Some("application/json")),
        "Cardea device exchange rejected"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            bytes.len() + chunk.len() <= MAX_TOKEN_RESPONSE_BYTES,
            "Cardea device response is too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Debug)]
pub(super) struct StoredPasskeyTransaction {
    provider_id: String,
    origin: String,
    challenge_id: String,
    nonce: String,
    source_ip: IpAddr,
    expires: Instant,
    created: Instant,
}

#[derive(Debug)]
pub enum CardeaPasskeyOptionsOutcome {
    Ready {
        public_key: serde_json::Value,
        expires_in: u64,
        cookie_token: String,
    },
    Unavailable,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConsumerPasskeyOptions {
    schema: String,
    challenge_id: String,
    expires_in: u64,
    #[serde(rename = "publicKey")]
    public_key: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConsumerSessionPolicy {
    schema: String,
    #[serde(rename = "lifetime_seconds")]
    _lifetime_seconds: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConsumerPasskeyResult {
    schema: String,
    id_token: String,
    subject: String,
    authenticated_at: u64,
    session_policy: RawConsumerSessionPolicy,
}

impl OidcProvider {
    #[must_use]
    pub fn cardea_consumer_passkey_available(&self) -> bool {
        self.cardea_device_configuration().is_ok()
            && Url::parse(&self.redirect_uri)
                .is_ok_and(|url| url.scheme() == "https" && url.host_str().is_some())
    }

    fn cardea_passkey_signing_material(&self) -> Result<(&str, &[u8; 32], String, String)> {
        self.cardea_device_configuration()?;
        let RuntimeClientAuthentication::PrivateKeyJwtEd25519 {
            key_id,
            signing_seed,
        } = &self.client_authentication
        else {
            anyhow::bail!("Cardea passkey requires Ed25519 private_key_jwt");
        };
        let redirect = Url::parse(&self.redirect_uri).context("parsing OIDC redirect_uri")?;
        let origin = redirect.origin().ascii_serialization();
        anyhow::ensure!(
            origin.starts_with("https://"),
            "Cardea passkey origin must be HTTPS"
        );
        let issuer = self.issuer.trim_end_matches('/').to_owned();
        Ok((key_id.as_str(), signing_seed, issuer, origin))
    }
}

async fn read_bounded_json(mut response: reqwest::Response) -> Result<Vec<u8>> {
    anyhow::ensure!(
        response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(';').next().map(str::trim) == Some("application/json")),
        "Cardea passkey response returned non-JSON content type"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            bytes.len().saturating_add(chunk.len()) <= MAX_PASSKEY_RESPONSE_BYTES,
            "Cardea passkey response is too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn valid_challenge_id(value: &str) -> bool {
    value.len() == 43
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl OidcTransactions {
    pub async fn begin_cardea_passkey(
        &self,
        provider: &OidcProvider,
        source_ip: IpAddr,
    ) -> Result<CardeaPasskeyOptionsOutcome> {
        if !provider.cardea_consumer_passkey_available() {
            return Ok(CardeaPasskeyOptionsOutcome::Unavailable);
        }
        {
            let mut entries = self.passkey_entries.lock();
            let now = Instant::now();
            entries.retain(|_, tx| tx.expires > now);
            let per_ip = entries
                .values()
                .filter(|tx| tx.source_ip == source_ip)
                .count();
            anyhow::ensure!(
                per_ip < MAX_TRANSACTIONS_PER_IP,
                "too many pending passkey transactions for source IP"
            );
            if entries.len() >= MAX_TRANSACTIONS
                && let Some(oldest) = entries
                    .iter()
                    .min_by_key(|(_, tx)| tx.created)
                    .map(|(key, _)| key.clone())
            {
                entries.remove(&oldest);
            }
        }
        let (key_id, signing_seed, issuer, origin) = provider.cardea_passkey_signing_material()?;
        let endpoint = format!("{issuer}/v1/consumer-passkey/options");
        let nonce = new_session_token()?;
        let assertion_id = new_session_token()?;
        let now = now_seconds()?;
        let assertion = client_assertion(
            signing_seed,
            key_id,
            &provider.client_id,
            &endpoint,
            &assertion_id,
            now,
        )
        .context("building Cardea passkey options client assertion")?;
        let response = provider
            .http
            .post(&endpoint)
            .json(&serde_json::json!({
                "client_id": provider.client_id,
                "client_assertion_type": CLIENT_ASSERTION_TYPE,
                "client_assertion": assertion,
                "origin": origin,
                "nonce": nonce,
            }))
            .send()
            .await
            .context("requesting Cardea consumer passkey options")?;
        if response.status() == reqwest::StatusCode::CONFLICT {
            return Ok(CardeaPasskeyOptionsOutcome::Unavailable);
        }
        anyhow::ensure!(
            response.status().is_success(),
            "Cardea consumer passkey options rejected"
        );
        let bytes = read_bounded_json(response).await?;
        let parsed: RawConsumerPasskeyOptions =
            serde_json::from_slice(&bytes).context("decoding Cardea passkey options")?;
        anyhow::ensure!(
            parsed.schema == CONSUMER_PASSKEY_OPTIONS_SCHEMA
                && valid_challenge_id(&parsed.challenge_id)
                && (1..=900).contains(&parsed.expires_in)
                && parsed.public_key.is_object(),
            "Cardea consumer passkey options policy mismatch"
        );
        let ttl = parsed.expires_in.min(TRANSACTION_TTL.as_secs());
        let cookie_token = new_session_token()?;
        let created = Instant::now();
        let stored = StoredPasskeyTransaction {
            provider_id: provider.id.clone(),
            origin,
            challenge_id: parsed.challenge_id,
            nonce,
            source_ip,
            expires: created + Duration::from_secs(ttl),
            created,
        };
        self.passkey_entries
            .lock()
            .insert(hex_sha256(cookie_token.as_bytes()), stored);
        Ok(CardeaPasskeyOptionsOutcome::Ready {
            public_key: parsed.public_key,
            expires_in: ttl,
            cookie_token,
        })
    }

    pub async fn complete_cardea_passkey(
        &self,
        provider: &OidcProvider,
        cookie_token: &str,
        assertion_response: &serde_json::Value,
    ) -> Result<VerifiedIdentity> {
        anyhow::ensure!(
            assertion_response.is_object(),
            "Cardea passkey response must be a JSON object"
        );
        let stored = self
            .passkey_entries
            .lock()
            .remove(&hex_sha256(cookie_token.as_bytes()))
            .context("Cardea passkey transaction missing")?;
        anyhow::ensure!(
            stored.expires > Instant::now(),
            "Cardea passkey transaction expired"
        );
        anyhow::ensure!(
            constant_time_equal(stored.provider_id.as_bytes(), provider.id.as_bytes()),
            "Cardea passkey provider mismatch"
        );
        let (key_id, signing_seed, issuer, origin) = provider.cardea_passkey_signing_material()?;
        anyhow::ensure!(stored.origin == origin, "Cardea passkey origin mismatch");
        let endpoint = format!("{issuer}/v1/consumer-passkey/verify");
        let assertion_id = new_session_token()?;
        let now = now_seconds()?;
        let client_jwt = client_assertion(
            signing_seed,
            key_id,
            &provider.client_id,
            &endpoint,
            &assertion_id,
            now,
        )
        .context("building Cardea passkey verify client assertion")?;
        let response = provider
            .http
            .post(&endpoint)
            .json(&serde_json::json!({
                "client_id": provider.client_id,
                "client_assertion_type": CLIENT_ASSERTION_TYPE,
                "client_assertion": client_jwt,
                "challenge_id": stored.challenge_id,
                "response": assertion_response,
            }))
            .send()
            .await
            .context("verifying Cardea consumer passkey")?;
        anyhow::ensure!(
            response.status().is_success(),
            "Cardea consumer passkey verification rejected"
        );
        let bytes = read_bounded_json(response).await?;
        let verified: RawConsumerPasskeyResult =
            serde_json::from_slice(&bytes).context("decoding Cardea passkey result")?;
        anyhow::ensure!(
            verified.schema == CONSUMER_PASSKEY_RESULT_SCHEMA
                && verified.session_policy.schema == CONSUMER_SESSION_POLICY_SCHEMA
                && verified.authenticated_at > 0
                && !verified.id_token.is_empty(),
            "Cardea consumer passkey result policy mismatch"
        );
        let identity = provider
            .verify_id_token(&verified.id_token, &stored.nonce, now_seconds()?)
            .await
            .context("Cardea passkey ID token verification failed")?;
        anyhow::ensure!(
            provider.accepts_identity(&identity)
                && constant_time_equal(verified.subject.as_bytes(), provider.subject.as_bytes()),
            "Cardea passkey subject is not allowed"
        );
        Ok(identity)
    }
}

#[must_use]
pub fn passkey_cookie_name(secure: bool) -> &'static str {
    if secure {
        PASSKEY_COOKIE_HOST
    } else {
        PASSKEY_COOKIE_PLAIN
    }
}

#[must_use]
pub fn passkey_transaction_cookie(token: &str, secure: bool, max_age: u64) -> String {
    let name = passkey_cookie_name(secure);
    if secure {
        format!("{name}={token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={max_age}")
    } else {
        format!("{name}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}")
    }
}

#[must_use]
pub fn clear_passkey_transaction_cookie(secure: bool) -> String {
    passkey_transaction_cookie("", secure, 0)
}

pub fn extract_passkey_cookie(cookie_header: Option<&str>, secure: bool) -> Result<Option<String>> {
    let Some(header) = cookie_header else {
        return Ok(None);
    };
    let name = passkey_cookie_name(secure);
    let matches: Vec<&str> = header
        .split(';')
        .filter_map(|part| part.trim().split_once('='))
        .filter(|(candidate, value)| *candidate == name && !value.is_empty())
        .map(|(_, value)| value)
        .collect();
    anyhow::ensure!(matches.len() <= 1, "duplicate Cardea passkey cookie");
    Ok(matches.first().map(|value| (*value).to_owned()))
}

#[cfg(test)]
mod passkey_tests {
    use super::*;

    #[test]
    fn passkey_cookie_uses_host_prefix_when_secure_and_rejects_duplicates() {
        let secure = passkey_transaction_cookie("tok123", true, 300);
        assert!(secure.starts_with("__Host-cowboy_cardea_passkey=tok123; Path=/;"));
        assert!(secure.contains("HttpOnly"));
        assert!(secure.contains("Secure"));
        assert!(secure.contains("SameSite=Lax"));
        assert!(!secure.contains("Domain="));

        let cleared = clear_passkey_transaction_cookie(true);
        assert!(cleared.starts_with("__Host-cowboy_cardea_passkey=; Path=/;"));
        assert!(cleared.contains("Max-Age=0"));

        assert_eq!(
            extract_passkey_cookie(Some("__Host-cowboy_cardea_passkey=abc"), true).unwrap(),
            Some("abc".to_owned())
        );
        assert!(
            extract_passkey_cookie(
                Some("__Host-cowboy_cardea_passkey=a; __Host-cowboy_cardea_passkey=b"),
                true
            )
            .is_err()
        );
    }

    #[test]
    fn oidc_passkey_signing_origin_follows_exact_transition_partner() {
        let mut provider = OidcProvider::cardea_device_fixture("https://cardea.example");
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
            provider.redirect_uri = format!("{configured}/api/auth/oidc/callback");
            assert_eq!(
                provider.cardea_passkey_signing_material().unwrap().3,
                configured
            );
            let alternate = provider.for_public_origin(companion);
            assert_eq!(
                alternate.cardea_passkey_signing_material().unwrap().3,
                companion
            );
            assert_eq!(
                provider
                    .for_public_origin("https://other.example")
                    .cardea_passkey_signing_material()
                    .unwrap()
                    .3,
                configured
            );
        }
    }

    #[tokio::test]
    async fn begin_cardea_passkey_signs_client_assertion_handles_409_and_consumes_once() {
        use axum::{Json, Router, http::StatusCode, response::IntoResponse, routing::post};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let options_calls = Arc::new(AtomicUsize::new(0));
        let seen_options = options_calls.clone();
        let verify_calls = Arc::new(AtomicUsize::new(0));
        let seen_verify = verify_calls.clone();
        let challenge_id = "c".repeat(43);
        let challenge_for_server = challenge_id.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .route(
                "/v1/consumer-passkey/options",
                post(move |Json(body): Json<serde_json::Value>| {
                    let seen_options = seen_options.clone();
                    let challenge_id = challenge_for_server.clone();
                    async move {
                        let attempt = seen_options.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(body["client_id"], "cowboy-production");
                        assert_eq!(body["client_assertion_type"], CLIENT_ASSERTION_TYPE);
                        assert_eq!(
                            body["origin"],
                            if attempt < 2 {
                                "https://cowboy.example"
                            } else {
                                "https://matrix.stormbird.xyz"
                            }
                        );
                        assert!(body["nonce"].as_str().is_some_and(|n| n.len() >= 32));
                        assert!(
                            body["client_assertion"]
                                .as_str()
                                .is_some_and(|jwt| jwt.split('.').count() == 3)
                        );
                        if attempt == 0 {
                            return (
                                StatusCode::CONFLICT,
                                Json(serde_json::json!({ "error": "passkey_unavailable" })),
                            )
                                .into_response();
                        }
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "schema": CONSUMER_PASSKEY_OPTIONS_SCHEMA,
                                "challenge_id": challenge_id,
                                "expires_in": 300,
                                "publicKey": {
                                    "challenge": "AQIDBA",
                                    "rpId": "stormbird.xyz",
                                    "timeout": 120000,
                                    "userVerification": "required",
                                }
                            })),
                        )
                            .into_response()
                    }
                }),
            )
            .route(
                "/v1/consumer-passkey/verify",
                post(move |Json(body): Json<serde_json::Value>| {
                    let seen_verify = seen_verify.clone();
                    async move {
                        seen_verify.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(body["client_id"], "cowboy-production");
                        assert_eq!(body["challenge_id"], "c".repeat(43));
                        (
                            StatusCode::UNAUTHORIZED,
                            Json(serde_json::json!({ "error": "passkey_rejected" })),
                        )
                            .into_response()
                    }
                }),
            );
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let provider = OidcProvider::cardea_device_fixture(&origin);
        assert!(provider.cardea_consumer_passkey_available());
        let tx = OidcTransactions::default();
        let ip: IpAddr = "127.0.0.1".parse().unwrap();

        // First call gets 409 -> Unavailable
        assert!(matches!(
            tx.begin_cardea_passkey(&provider, ip).await.unwrap(),
            CardeaPasskeyOptionsOutcome::Unavailable
        ));

        // Second call gets 200 -> Ready with cookie token and publicKey
        let cookie_token = match tx.begin_cardea_passkey(&provider, ip).await.unwrap() {
            CardeaPasskeyOptionsOutcome::Ready {
                public_key,
                expires_in,
                cookie_token,
            } => {
                assert_eq!(expires_in, 300);
                assert_eq!(public_key["rpId"], "stormbird.xyz");
                cookie_token
            }
            CardeaPasskeyOptionsOutcome::Unavailable => panic!("expected Ready"),
        };

        // First verify consumes the single-use cookie and posts to Cardea
        assert!(
            tx.complete_cardea_passkey(
                &provider,
                &cookie_token,
                &serde_json::json!({ "id": "cred" })
            )
            .await
            .is_err()
        );
        assert_eq!(verify_calls.load(Ordering::SeqCst), 1);

        // Replay of the same cookie fails locally without another upstream request
        assert!(
            tx.complete_cardea_passkey(
                &provider,
                &cookie_token,
                &serde_json::json!({ "id": "cred" })
            )
            .await
            .is_err()
        );
        assert_eq!(verify_calls.load(Ordering::SeqCst), 1);

        let mut cowboy = provider.clone();
        cowboy.redirect_uri = "https://cowboy.stormbird.xyz/api/auth/oidc/callback".to_owned();
        let matrix = cowboy.for_public_origin("https://matrix.stormbird.xyz");
        let CardeaPasskeyOptionsOutcome::Ready { cookie_token, .. } =
            tx.begin_cardea_passkey(&matrix, ip).await.unwrap()
        else {
            panic!("expected transition challenge");
        };
        let error = tx
            .complete_cardea_passkey(&cowboy, &cookie_token, &serde_json::json!({"id":"cred"}))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("origin mismatch"));
        assert_eq!(
            verify_calls.load(Ordering::SeqCst),
            1,
            "wrong origin must not reach upstream"
        );
        assert_eq!(options_calls.load(Ordering::SeqCst), 3);
        server.abort();
    }
}

#[cfg(feature = "test-support")]
#[path = "oidc_passkey_fixture.rs"]
pub mod passkey_fixture;
