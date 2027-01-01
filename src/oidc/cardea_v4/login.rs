use super::*;
use cardea_core::kernel_v4::assertion_v5::{AccessTokenV5, ConfirmationV5};
use cardea_oidc_client::v4::{VerifiedV4IdToken, verify_v4_access_token, verify_v4_id_token};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Tokens {
    access_token: String,
    id_token: String,
    token_type: String,
    expires_in: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Introspection {
    active: bool,
    iss: String,
    sub: String,
    aud: String,
    scope: String,
    iat: i64,
    exp: i64,
    cnf: Object<ConfirmationV5>,
    key_generation: u64,
    capability_generation: u64,
    account_epoch: u64,
}

// Serde also accepts positional sequences for derived structs. Require maps
// while retaining the SDK's duplicate-field checks on the original input.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> std::result::Result<Self, D::Error> {
        struct Visitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        decoder.deserialize_map(Visitor(std::marker::PhantomData))
    }
}

fn access_matches_introspection(access: &AccessTokenV5, live: &Introspection) -> bool {
    live.active
        && live.iss == access.iss
        && live.sub == access.sub
        && live.aud == access.aud
        && live.scope == access.scope
        && live.iat == access.iat
        && live.exp == access.exp
        && live.cnf.0 == access.cnf
        && live.key_generation == access.key_generation
        && live.capability_generation == access.capability_generation
        && live.account_epoch == access.account_epoch
}

fn component(text: &str) -> String {
    let mut result = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            result.push(char::from(b))
        } else {
            use std::fmt::Write;
            write!(result, "%{b:02X}").expect("string write");
        }
    }
    result
}

impl Profile {
    async fn form<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        mut fields: Vec<(String, String)>,
    ) -> Result<T> {
        fields.push(("client_assertion_type".into(), CLIENT_ASSERTION_TYPE.into()));
        fields.sort_unstable();
        let prefix = fields
            .into_iter()
            .map(|(k, v)| format!("{k}={}", component(&v)))
            .collect::<Vec<_>>()
            .join("&");
        let now = i64::try_from(now_seconds()?)?;
        let jti = random_jti()?;
        let signed = match &self.key {
            PrincipalKey::Ed25519(key) => {
                cardea_oidc_client::oidc::client_assertion(key, &self.config.client_id, jti, now)
            }
            PrincipalKey::Hybrid(key) => {
                let mut rnd = [0; 32];
                rand::rngs::OsRng.try_fill_bytes(&mut rnd)?;
                sign_cardea_assertion(
                    key,
                    Some(self.binding()),
                    "POST",
                    url,
                    prefix.as_bytes(),
                    jti,
                    now,
                    &rnd,
                )
            }
        }
        .map_err(invalid)?;
        self.send(
            self.http
                .post(url)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(format!("{prefix}&client_assertion={signed}")),
        )
        .await
    }

    pub(in crate::oidc) async fn par(
        &self,
        provider: &OidcProvider,
        fields: Vec<(String, String)>,
    ) -> Result<String> {
        let url = format!("{}/par", self.config.issuer);
        let response: PushedAuthorizationResponse = if self.key.interface() == Interface::V1 {
            #[derive(Deserialize)]
            struct Par {
                request_uri: String,
                expires_in: u64,
            }
            let Object(par): Object<Par> = self.form(&url, fields).await?;
            ensure!(par.expires_in == 300, INVALID);
            PushedAuthorizationResponse {
                request_uri: par.request_uri,
                expires_in: par.expires_in,
            }
        } else {
            self.form(&url, fields).await?
        };
        raw::<32>(response.request_uri.strip_prefix(PREFIX).context(INVALID)?)?;
        let location = provider.pushed_authorization_location(response)?;
        let id = par_id(&location)?;
        let now = Instant::now();
        let mut pushed = self.pushed.lock();
        pushed.retain(|_, expiry| *expiry > now);
        ensure!(!pushed.contains_key(&id), INVALID);
        if pushed.len() >= MAX_TRANSACTIONS
            && let Some(oldest) = pushed
                .iter()
                .min_by_key(|(_, expiry)| **expiry)
                .map(|(key, _)| key.clone())
        {
            pushed.remove(&oldest);
        }
        pushed.insert(id, now + TRANSACTION_TTL);
        Ok(location)
    }

    pub(super) fn validate_pair(
        &self,
        tokens: &Tokens,
        tx: &OidcTransaction,
        now: u64,
    ) -> Result<(VerifiedV4IdToken, AccessTokenV5)> {
        let c = &self.config;
        let (Mode::V4(cfg), Sets::Hybrid(h)) = (&c.mode, &self.sets) else {
            anyhow::bail!(INVALID)
        };
        let now_i64 = i64::try_from(now)?;
        ensure!(
            tokens.token_type == "PoP" && tokens.expires_in == 300,
            INVALID
        );
        let id = verify_v4_id_token(
            &tokens.id_token,
            &h.id_jwks,
            ISSUER,
            &c.client_id,
            &tx.nonce,
            now_i64,
        )
        .map_err(invalid)?;
        let auth_time = u64::try_from(id.auth_time).map_err(invalid)?;
        ensure!(
            id.sub == c.subject
                && tx.v4_request.as_ref() == Some(&id.request_id)
                && auth_time > 0
                && auth_time.saturating_add(10) >= tx.started_at_unix_secs
                && id.iat <= now_i64 + 5
                && id.exp == id.iat + 300,
            INVALID
        );
        let at = verify_v4_access_token(
            &tokens.access_token,
            &h.access_jwks,
            ISSUER,
            &cfg.identity_audience,
            "openid",
            now_i64,
        )
        .map_err(invalid)?;
        ensure!(
            at.sub == c.client_id
                && at.iat >= id.iat
                && at.iat <= now_i64 + 5
                && at.exp == at.iat + 300
                && at.cnf.kid == c.kid
                && at.account_epoch == c.account_epoch
                && at.key_generation == c.key_generation
                && at.capability_generation == c.capability_generation,
            INVALID
        );
        Ok((id, at))
    }

    pub async fn exchange(
        &self,
        store: &Store,
        tx: &OidcTransaction,
        code: &str,
    ) -> Result<VerifiedIdentity> {
        let c = &self.config;
        raw::<32>(code)?;
        ensure!(
            tx.provider_id == "cardea"
                && tx.redirect_uri == c.redirect_uri
                && tx.v4_request.is_some(),
            INVALID
        );
        let url = format!("{}/token", c.issuer);
        let fields = vec![
            ("grant_type".into(), "authorization_code".into()),
            ("client_id".into(), c.client_id.clone()),
            ("redirect_uri".into(), c.redirect_uri.clone()),
            ("code".into(), code.into()),
            ("code_verifier".into(), tx.pkce_verifier.clone()),
        ];
        if self.key.interface() == Interface::V1 {
            #[derive(Deserialize)]
            struct Response {
                access_token: String,
                id_token: String,
                token_type: String,
                scope: String,
                expires_in: u64,
            }
            let Object(t): Object<Response> = self.form(&url, fields).await?;
            ensure!(
                t.token_type == "Bearer"
                    && t.scope == "openid"
                    && t.expires_in == 300
                    && !t.access_token.is_empty(),
                INVALID
            );
            let url = Interface::V1.jwks_url(SigningSet::Id);
            let bytes = self.send_raw(self.http.get(&url)).await?;
            let id = cardea_oidc_client::oidc::verify_id_token(
                &t.id_token,
                &url,
                &bytes,
                &c.client_id,
                Some(&tx.nonce),
                i64::try_from(now_seconds()?)?,
            )
            .map_err(invalid)?;
            ensure!(
                id.sub == c.subject
                    && id.auth_time
                        >= i64::try_from(tx.started_at_unix_secs)?
                            .saturating_sub(cardea_oidc_client::v4::V4_CLOCK_SKEW_SECS),
                INVALID
            );
            return Ok(VerifiedIdentity {
                issuer: id.iss,
                subject: id.sub,
                issued_at: id.iat.try_into()?,
                authenticated_at: Some(id.auth_time.try_into()?),
                session_id: None,
                authentication_methods: vec![],
                authentication_context: None,
            });
        }
        let tokens: Tokens = self.form(&url, fields).await?;
        self.check_sets().await?;
        let (id, access) = self.validate_pair(&tokens, tx, now_seconds()?)?;
        let Object(live): Object<Introspection> = self
            .post(
                store,
                "/v4/introspect",
                json!({"token": tokens.access_token}),
            )
            .await?;
        ensure!(access_matches_introspection(&access, &live), INVALID);
        store
            .admit_v4_login(&id.request_id, &id.receipt_jti)
            .await?;
        ensure!(
            i64::try_from(now_seconds()?)? < id.exp.min(access.exp),
            INVALID
        );
        Ok(VerifiedIdentity {
            issuer: id.iss,
            subject: id.sub,
            issued_at: u64::try_from(id.iat)?,
            authenticated_at: Some(u64::try_from(id.auth_time)?),
            session_id: None,
            authentication_methods: vec![],
            authentication_context: None,
        })
    }
}
