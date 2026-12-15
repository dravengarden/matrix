use super::*;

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
pub(super) struct Identity {
    iss: String,
    sub: String,
    aud: String,
    iat: u64,
    exp: u64,
    nonce: String,
    auth_time: u64,
    request_id: String,
    receipt_jti: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    kid: String,
    jkt: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Access {
    iss: String,
    sub: String,
    aud: String,
    scope: String,
    iat: u64,
    exp: u64,
    cnf: Confirmation,
    key_generation: u64,
    capability_generation: u64,
    account_epoch: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Introspection {
    active: bool,
    iss: String,
    sub: String,
    aud: String,
    scope: String,
    iat: u64,
    exp: u64,
    cnf: Confirmation,
    key_generation: u64,
    capability_generation: u64,
    account_epoch: u64,
}

impl From<Introspection> for Access {
    fn from(live: Introspection) -> Self {
        Self {
            iss: live.iss,
            sub: live.sub,
            aud: live.aud,
            scope: live.scope,
            iat: live.iat,
            exp: live.exp,
            cnf: live.cnf,
            key_generation: live.key_generation,
            capability_generation: live.capability_generation,
            account_epoch: live.account_epoch,
        }
    }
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
        let signed = self.assertion(url, prefix.as_bytes(), now_seconds()?, &random_id()?)?;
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
        let response: PushedAuthorizationResponse =
            self.form(&format!("{ISSUER}/par"), fields).await?;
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
    ) -> Result<(Identity, Access)> {
        let c = &self.config;
        ensure!(
            tokens.token_type == "PoP" && tokens.expires_in == 300,
            INVALID
        );
        let id: Identity = verify(&c.id_jwks, "id+jwt", &tokens.id_token)?;
        raw::<16>(&id.receipt_jti)?;
        raw::<32>(&id.request_id)?;
        ensure!(
            id.iss == ISSUER
                && id.aud == c.client_id
                && id.sub == c.subject
                && id.nonce == tx.nonce
                && tx.v4_request.as_ref() == Some(&id.request_id)
                && id.auth_time > 0
                && id.auth_time.saturating_add(10) >= tx.started_at_unix_secs
                && id.auth_time <= id.iat
                && id.iat <= now + 5
                && id.exp > now
                && id.exp == id.iat + 300,
            INVALID
        );
        let at: Access = verify(&c.access_jwks, "cardea-at+jwt", &tokens.access_token)?;
        ensure!(
            at.iss == ISSUER
                && at.sub == c.client_id
                && at.aud == c.identity_audience
                && at.scope == "openid"
                && at.iat >= id.iat
                && at.iat <= now + 5
                && at.exp > now
                && at.exp == at.iat + 300
                && at.cnf.kid == c.kid
                && at.cnf.jkt == self.thumbprint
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
        let tokens: Tokens = self
            .form(
                &format!("{ISSUER}/token"),
                vec![
                    ("grant_type".into(), "authorization_code".into()),
                    ("client_id".into(), c.client_id.clone()),
                    ("redirect_uri".into(), c.redirect_uri.clone()),
                    ("code".into(), code.into()),
                    ("code_verifier".into(), tx.pkce_verifier.clone()),
                ],
            )
            .await?;
        self.check_sets().await?;
        let (id, access) = self.validate_pair(&tokens, tx, now_seconds()?)?;
        let live: Introspection = self
            .post(
                store,
                "/v4/introspect",
                json!({"token":tokens.access_token}),
            )
            .await?;
        ensure!(live.active && Access::from(live) == access, INVALID);
        store
            .admit_v4_login(&id.request_id, &id.receipt_jti)
            .await?;
        ensure!(now_seconds()? < id.exp.min(access.exp), INVALID);
        Ok(VerifiedIdentity {
            issuer: id.iss,
            subject: id.sub,
            issued_at: id.iat,
            authenticated_at: Some(id.auth_time),
            session_id: None,
            authentication_methods: vec![],
            authentication_context: None,
        })
    }
}
