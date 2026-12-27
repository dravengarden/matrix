//! The device login that the old command line client keeps in a private file.
//! File format, lock and signature were read in `client_auth.rs` and
//! `client_auth_client.rs` of the old server at 68e580ad7a.
use crate::{now_ms, stop};
use anyhow::{Context, Result, ensure};
use archive::digest;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer, SigningKey};
use rustix::fs::{Mode, OFlags, open};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::{
    fs::{File, TryLockError},
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

/// Renew this long before the end, as the old client does.
const MARGIN_MS: u64 = 30_000;
pub const RENEWAL: &str = "/api/auth/device/refresh";

pub struct Credential {
    path: PathBuf,
    fields: Map<String, Value>,
}

#[derive(Deserialize)]
struct Renewed {
    device_id: String,
    access_token: String,
    access_expires_at_ms: u64,
    refresh_token: String,
    refresh_expires_at_ms: u64,
}

fn private(path: &Path, flags: OFlags) -> Result<File> {
    let flags = flags | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = File::from(open(path, flags, Mode::RUSR | Mode::WUSR)?);
    let info = file.metadata()?;
    ensure!(
        info.is_file() && info.permissions().mode() & 0o077 == 0,
        "the credential must be a private file"
    );
    Ok(file)
}

fn load(path: &Path) -> Result<Map<String, Value>> {
    let mut text = Vec::new();
    private(path, OFlags::RDONLY)?
        .take(64 * 1024)
        .read_to_end(&mut text)?;
    // The parser's message could quote a secret.
    serde_json::from_slice(&text).map_err(|_| anyhow::anyhow!("the credential cannot be read"))
}

fn nonce() -> Result<String> {
    let mut bytes = [0; 18];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("no randomness"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Credential {
    pub fn read(path: &Path) -> Result<Self> {
        let path = path.canonicalize().context("the credential is missing")?;
        let fields = load(&path).context("the credential cannot be used")?;
        let this = Self { path, fields };
        ensure!(
            this.fields.get("version") == Some(&1.into()),
            "unknown credential version"
        );
        for name in ["device_id", "access_token", "private_key"] {
            this.text(name)?;
        }
        Ok(this)
    }

    fn text(&self, name: &str) -> Result<&str> {
        self.fields
            .get(name)
            .and_then(Value::as_str)
            .with_context(|| format!("the credential has no {name}"))
    }

    fn lasts(&self, name: &str, margin: u64) -> bool {
        self.fields
            .get(name)
            .and_then(Value::as_u64)
            .is_some_and(|end| end > now_ms() + margin)
    }

    fn sign(&self, token: &str, method: &str, target: &str) -> Result<Vec<(&'static str, String)>> {
        let key = URL_SAFE_NO_PAD
            .decode(self.text("private_key")?)
            .ok()
            .and_then(|key| <[u8; 32]>::try_from(key).ok())
            .context("the credential has an invalid key")?;
        let (time, nonce) = (now_ms(), nonce()?);
        let proof = format!(
            "cowboy-device-proof-v1\n{method}\n{target}\n{time}\n{nonce}\n{}",
            digest(token.as_bytes())
        );
        let signature = SigningKey::from_bytes(&key).sign(proof.as_bytes());
        Ok(vec![
            ("authorization", format!("Bearer {token}")),
            ("x-cowboy-device-id", self.text("device_id")?.to_owned()),
            ("x-cowboy-proof-time", time.to_string()),
            ("x-cowboy-proof-nonce", nonce),
            (
                "x-cowboy-proof",
                URL_SAFE_NO_PAD.encode(signature.to_bytes()),
            ),
        ])
    }

    pub fn token(&self) -> Result<String> {
        self.text("access_token").map(str::to_owned)
    }

    pub fn usable(&self) -> bool {
        self.lasts("access_expires_at_ms", MARGIN_MS)
    }

    pub fn headers(&self, target: &str) -> Result<Vec<(&'static str, String)>> {
        self.sign(self.text("access_token")?, "GET", target)
    }

    /// Take over a newer token from the file, or renew it under the lock that
    /// the old client uses. Never starts a login.
    pub async fn renew(&mut self, http: &reqwest::Client, base: &str) -> Result<()> {
        let spent = self.token()?;
        let lock = private(
            &self.path.with_extension("lock"),
            OFlags::RDWR | OFlags::CREATE,
        )?;
        let mut tries = 0;
        while let Err(error) = lock.try_lock() {
            if !matches!(error, TryLockError::WouldBlock) || tries == 300 {
                return stop("the credential is in use by another program");
            }
            tries += 1;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.fields = load(&self.path)?;
        if self.token()? != spent && self.usable() {
            return Ok(());
        }
        if self
            .fields
            .get("cardea_profile")
            .is_some_and(|p| !p.is_null())
        {
            return stop(
                "the login has to be renewed by the old command line client; any read command does it",
            );
        }
        if !self.lasts("refresh_expires_at_ms", 0) {
            return stop("the login has ended; a person has to sign this device in again");
        }
        let mut request = http.post(format!("{base}{RENEWAL}"));
        for (name, value) in self.sign(self.text("refresh_token")?, "POST", RENEWAL)? {
            request = request.header(name, value);
        }
        let Ok(response) = request.send().await else {
            return stop("no answer to the renewal of the login; check the login before going on");
        };
        if !response.status().is_success() {
            return stop(format!(
                "the renewal of the login was refused with {}",
                response.status().as_u16()
            ));
        }
        let new: Renewed = response
            .bytes()
            .await
            .ok()
            .and_then(|body| serde_json::from_slice(&body).ok())
            .context("the renewal of the login has an unknown answer")?;
        ensure!(
            new.device_id == self.text("device_id")?,
            "the renewal is for another device"
        );
        for (name, value) in [
            ("access_token", new.access_token.into()),
            ("access_expires_at_ms", new.access_expires_at_ms.into()),
            ("refresh_token", new.refresh_token.into()),
            ("refresh_expires_at_ms", new.refresh_expires_at_ms.into()),
        ] {
            self.fields.insert(name.to_owned(), value);
        }
        let folder = self.path.parent().context("invalid credential path")?;
        // Created with mode 0600.
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(&serde_json::to_vec_pretty(&self.fields)?)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)
            .map_err(|_| anyhow::anyhow!("the renewed login cannot be stored"))?;
        File::open(folder)?.sync_all()?;
        Ok(())
    }
}
