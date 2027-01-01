use super::*;
impl OidcProvider {
    /// The reserved Cardea provider owns this versioned identity extension.
    /// Product account mapping and permissions remain Cowboy-owned.
    pub fn cardea_device_configuration(&self) -> Result<serde_json::Value> {
        anyhow::ensure!(
            self.id == "cardea"
                && matches!(
                    self.client_authentication,
                    RuntimeClientAuthentication::PrivateKeyJwtEd25519 { .. }
                ),
            "Cardea device identity is unavailable"
        );
        let origin = Url::parse(&self.issuer)?;
        anyhow::ensure!(
            origin.path() == "/" && origin.query().is_none() && origin.fragment().is_none(),
            "Cardea issuer must be an origin"
        );
        Ok(
            serde_json::json!({"schema":"dravengarden.cowboy.cardea-device-configuration/v1", "issuer":origin.origin().ascii_serialization(), "client_id":self.client_id}),
        )
    }

    pub async fn exchange_cardea_device(
        &self,
        token: &str,
        assertion: &str,
        expected_key: &str,
    ) -> Result<CardeaDeviceIdentity> {
        self.cardea_device_configuration()?;
        anyhow::ensure!(
            token.len() <= 128 && assertion.len() <= 8192,
            "invalid device evidence"
        );
        crate::client_auth::decode_public_key(expected_key)?;
        let now = now_seconds()?;
        let mut form = vec![
            ("grant_type".into(), "client_credentials".into()),
            ("client_id".into(), self.client_id.clone()),
        ];
        self.append_client_authentication(&mut form, &self.token_endpoint, now)?;
        let response = self
            .http
            .post(&self.token_endpoint)
            .form(&form)
            .send()
            .await?;
        let value = bounded_device_json(response).await?;
        anyhow::ensure!(
            value["token_type"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("Bearer")),
            "invalid consumer token type"
        );
        let access = value["access_token"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 8192)
            .context("invalid consumer token")?;
        let endpoint = format!(
            "{}/v1/device-grant-exchanges",
            self.issuer.trim_end_matches('/')
        );
        let response = self
            .http
            .post(endpoint)
            .bearer_auth(access)
            .json(&serde_json::json!({"access_token":token,"assertion":assertion}))
            .send()
            .await?;
        let identity: CardeaDeviceIdentity =
            serde_json::from_value(bounded_device_json(response).await?)?;
        // Validate against receipt time, after both HTTP exchanges. A small
        // issuer clock allowance never expands Cowboy's own five-minute cap.
        identity.validate(&self.client_id, &self.subject, expected_key, now_seconds()?)?;
        Ok(identity)
    }

    /// Closed application-side transport for the generic authorization SDK.
    /// The provider owns the issuer and private service key; caller input
    /// cannot select a destination or obtain the service credential.
    pub async fn cardea_authorization_post(
        &self,
        exchange: bool,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.cardea_device_configuration()?;
        let mut form = vec![
            ("grant_type".into(), "client_credentials".into()),
            ("client_id".into(), self.client_id.clone()),
        ];
        self.append_client_authentication(&mut form, &self.token_endpoint, now_seconds()?)?;
        let value = bounded_device_json(
            self.http
                .post(&self.token_endpoint)
                .form(&form)
                .send()
                .await?,
        )
        .await?;
        anyhow::ensure!(
            value["token_type"]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case("bearer")),
            "invalid service token"
        );
        let token = value["access_token"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 8192)
            .context("invalid service token")?;
        let path = if exchange {
            "/v1/device-grant-exchanges"
        } else {
            "/v2/operations"
        };
        let mut response = self
            .http
            .post(format!("{}{path}", self.issuer.trim_end_matches('/')))
            .bearer_auth(token)
            .json(body)
            .send()
            .await?;
        if !response.status().is_success() {
            use cardea_authorization::Error;
            return Err(match response.status().as_u16() {
                401 => Error::AuthenticationRequired,
                403 => Error::PermissionDenied,
                409 => Error::Conflict,
                400 => Error::InvalidContract,
                _ => Error::Unavailable,
            }
            .into());
        }
        anyhow::ensure!(
            response.status().is_success()
                && response
                    .headers()
                    .get(CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.split(';').next() == Some("application/json")),
            "authorization request rejected"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            anyhow::ensure!(
                chunk.len()
                    <= cardea_legacy::authorization::MAX_DOCUMENT_BYTES.saturating_sub(bytes.len()),
                "authorization response too large"
            );
            bytes.extend_from_slice(&chunk);
        }
        cardea_legacy::authorization::decode(&bytes)
            .map_err(|error| anyhow::anyhow!("invalid authorization response: {error:?}"))
    }

    pub fn cardea_subject_matches(&self, subject: &str) -> bool {
        self.id == "cardea" && constant_time_equal(subject.as_bytes(), self.subject.as_bytes())
    }
    pub fn cardea_product_device_id(&self, grant: &str) -> Result<String> {
        let config = self.cardea_device_configuration()?;
        Ok(
            crate::digest::hex_sha256(&serde_json::to_vec(&serde_json::json!([
                "cardea-device/v1",
                config["issuer"],
                config["client_id"],
                grant,
            ]))?)[..32]
                .to_owned(),
        )
    }
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = read_protected_file(path)?;
        #[derive(Deserialize)]
        struct Selection {
            #[serde(default)]
            protocol: String,
        }
        let selected: Selection =
            crate::credentials::decode_private_json(&bytes, "Cardea protocol")?;
        if matches!(selected.protocol.as_str(), "v4" | "v1") {
            return cardea_v4::load(&bytes);
        }
        let document: ProviderDocument =
            crate::credentials::decode_private_json(&bytes, "OIDC provider config")?;
        anyhow::ensure!(
            document.schema == CONFIG_SCHEMA,
            "unsupported OIDC provider config"
        );
        anyhow::ensure!(
            valid_label(&document.display_name, 64),
            "OIDC display_name must be 1-64 printable characters"
        );
        anyhow::ensure!(
            valid_identifier(&document.client_id)
                && valid_identifier(&document.client_key_id)
                && valid_identifier(&document.id_token_key_id)
                && valid_identifier(&document.subject),
            "OIDC identifiers are invalid"
        );
        let account = crate::credentials::normalize_username(&document.account)
            .context("normalizing OIDC account mapping")?;
        let admin_account = document
            .admin_account
            .as_deref()
            .map(crate::credentials::normalize_username)
            .transpose()
            .context("normalizing OIDC admin account mapping")?;
        let issuer = exact_https_origin(&document.issuer)?;
        let redirect = exact_https_url(&document.redirect_uri)?;
        anyhow::ensure!(
            redirect.path() == "/api/auth/oidc/callback" && redirect.query().is_none(),
            "OIDC redirect_uri must use the fixed Matrix callback"
        );
        anyhow::ensure!(
            document.client_private_key_file.is_absolute(),
            "OIDC client_private_key_file must be absolute"
        );
        let private: PrivateJwk =
            serde_json::from_slice(&read_protected_file(&document.client_private_key_file)?)
                .context("decoding OIDC client private JWK")?;
        anyhow::ensure!(
            private.kty == "OKP" && private.crv == "Ed25519",
            "OIDC client key must be Ed25519"
        );
        let client_signing_seed = decode_32(&private.d, "OIDC client private key")?;
        let client_public = decode_32(&private.x, "OIDC client public key")?;
        anyhow::ensure!(
            SigningKey::from_bytes(&client_signing_seed)
                .verifying_key()
                .as_bytes()
                == &client_public,
            "OIDC client private JWK is inconsistent"
        );
        anyhow::ensure!(
            document.id_token_public_key_jwk.kty == "OKP"
                && document.id_token_public_key_jwk.crv == "Ed25519",
            "OIDC ID-token key must be Ed25519"
        );
        let id_token_verifying_key = decode_32(
            &document.id_token_public_key_jwk.x,
            "OIDC ID-token public key",
        )?;
        let issuer = issuer.as_str().trim_end_matches('/').to_owned();
        let authorization_endpoint = Url::parse(&format!("{issuer}/oauth2/authorize"))?;
        let token_endpoint = format!("{issuer}/oauth2/token");
        let end_session_endpoint = document
            .end_session_endpoint
            .as_deref()
            .map(exact_https_url)
            .transpose()?;
        reject_v4_endpoints(end_session_endpoint.iter().map(Url::as_str))?;
        let post_logout_redirect_uri = document
            .post_logout_redirect_uri
            .as_deref()
            .map(|value| validate_post_logout_redirect_uri(value, &redirect))
            .transpose()?;
        anyhow::ensure!(
            post_logout_redirect_uri.is_none() || end_session_endpoint.is_some(),
            "OIDC post-logout redirect requires an end-session endpoint"
        );
        let http = build_oidc_http_client()?;
        Ok(Self {
            id: "cardea".to_owned(),
            display_name: document.display_name,
            button_label: "Continue with Cardea".to_owned(),
            issuer,
            authorization_endpoint,
            pushed_authorization_request_endpoint: None,
            token_endpoint,
            jwks_uri: None,
            end_session_endpoint,
            post_logout_redirect_uri,
            scopes: "openid".to_owned(),
            authorization_parameters: BTreeMap::new(),
            client_id: document.client_id,
            client_authentication: RuntimeClientAuthentication::PrivateKeyJwtEd25519 {
                key_id: document.client_key_id,
                signing_seed: client_signing_seed,
            },
            id_token_verifier: IdTokenVerifier::PinnedEd25519 {
                key_id: document.id_token_key_id,
                verifying_key: id_token_verifying_key,
            },
            subject: document.subject,
            account,
            admin_account,
            redirect_uri: document.redirect_uri,
            http,
        })
    }
}
