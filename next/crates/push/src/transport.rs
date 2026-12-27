//! Web Push request construction adapted from src/web_push.rs at
//! 68e580ad7ad79c634f211474a3e522253b27a265.
use super::*;
use p256::{
    PublicKey,
    ecdsa::{Signature, SigningKey, signature::Signer},
};
use reqwest::Url;
use std::{
    os::unix::fs::PermissionsExt,
    time::{SystemTime, UNIX_EPOCH},
};
use web_push_native::{Auth, WebPushBuilder};

pub(super) struct Sender {
    pub client: reqwest::Client,
    pub public: String,
    key: SigningKey,
    subject: String,
    origins: Vec<String>,
}

impl Sender {
    pub fn new(cfg: &Config) -> Result<Self> {
        ensure!(!cfg.origins.is_empty(), "push origins required");
        for origin in &cfg.origins {
            let url = Url::parse(origin)?;
            ensure!(
                url.scheme() == "https"
                    && url.domain().is_some()
                    && url.origin().ascii_serialization() == *origin,
                "invalid push origin"
            );
        }
        ensure!(
            matches!(Url::parse(&cfg.subject)?.scheme(), "mailto" | "https"),
            "invalid contact"
        );
        let meta = std::fs::symlink_metadata(&cfg.private_key_file)?;
        ensure!(
            cfg.private_key_file.is_absolute()
                && meta.is_file()
                && meta.permissions().mode() & 0o077 == 0
                && meta.len() == 32,
            "invalid key file"
        );
        let key = SigningKey::from_slice(&std::fs::read(&cfg.private_key_file)?)?;
        let public = URL_SAFE_NO_PAD.encode(key.verifying_key().to_encoded_point(false).as_bytes());
        let client = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(5))
            .build()?;
        Ok(Self {
            client,
            public,
            key,
            subject: cfg.subject.clone(),
            origins: cfg.origins.clone(),
        })
    }
    pub fn validate(&self, endpoint: &str, keys: &Keys) -> Result<(PublicKey, Auth)> {
        let url = Url::parse(endpoint)?;
        ensure!(
            url.as_str() == endpoint
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
                && self.origins.contains(&url.origin().ascii_serialization()),
            "invalid endpoint"
        );
        let bytes = URL_SAFE_NO_PAD.decode(&keys.p256dh)?;
        ensure!(bytes.len() == 65, "invalid public key");
        let auth: [u8; 16] = URL_SAFE_NO_PAD
            .decode(&keys.auth)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid auth"))?;
        Ok((PublicKey::from_sec1_bytes(&bytes)?, auth.into()))
    }
}

impl Push {
    pub(super) fn build(&self, item: &Delivery) -> Result<reqwest::Request> {
        let (key, auth) = self.sender.validate(&item.endpoint, &item.keys)?;
        let url = Url::parse(&item.endpoint)?;
        let header = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let exp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 3600;
        let claims=URL_SAFE_NO_PAD.encode(serde_json::to_vec(&serde_json::json!({"aud":url.origin().ascii_serialization(),"exp":exp,"sub":self.sender.subject}))?);
        let unsigned = format!("{header}.{claims}");
        let signature: Signature = self.sender.key.sign(unsigned.as_bytes());
        let authorization = format!(
            "vapid t={unsigned}.{}, k={}",
            URL_SAFE_NO_PAD.encode(signature.to_bytes()),
            self.sender.public
        );
        let request = WebPushBuilder::new(item.endpoint.parse()?, key, auth)
            .with_valid_duration(Duration::from_secs(300))
            .build(serde_json::to_vec(&item.notice)?)?;
        let (parts, body) = request.into_parts();
        Ok(self
            .sender
            .client
            .post(url)
            .headers(parts.headers)
            .header("authorization", authorization)
            .body(body)
            .build()?)
    }
}
