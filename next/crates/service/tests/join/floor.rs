//! The signed network facts a Google worker needs before it may start.
use super::*;

thread_local! {
    /// Answered by every socket of this test, once `set` was called.
    static RULE: std::cell::RefCell<Option<Floor>> = const { std::cell::RefCell::new(None) };
}
/// Writes the rule for the key this test enrolls with and returns its part
/// of the configuration.
pub fn set(root: &Path) -> Result<Value> {
    set_for(root, "google")
}
/// The same for a worker of this vendor, and of no other.
pub fn set_for(root: &Path, vendor: &'static str) -> Result<Value> {
    let key = root.join("key");
    let public = if key.exists() {
        fs::read_to_string(key.with_extension("pub"))?
    } else {
        keypair(&key)?
    };
    let (path, digest) = Floor::policy(root, public.trim(), vendor)?;
    let mut rule = json!({"path":path,"digest":digest});
    if vendor == "anthropic" {
        rule["anthropic"] = json!(true);
    }
    let connection = String::new();
    RULE.set(Some(Floor {
        key,
        digest,
        connection,
        vendor,
    }));
    Ok(rule)
}
/// A new connection signs under its own challenge.
pub fn connected(challenge: &Value) {
    RULE.with_borrow_mut(|rule| {
        if let (Some(rule), Some(id)) = (rule, challenge["challenge_id"].as_str()) {
            rule.connection = id.into();
        }
    });
}
pub fn reply(ping: &[u8]) -> Result<Option<String>> {
    RULE.with_borrow(|rule| rule.as_ref().map(|r| r.answer(ping)).transpose())
        .map(Option::flatten)
}
/// The network rule of the synthetic Machine. Each connection asks for it
/// again, and a Google worker starts only after a signed answer.
pub struct Floor {
    pub key: PathBuf,
    pub digest: String,
    pub connection: String,
    pub vendor: &'static str,
}
impl Floor {
    const ADDRESS: &str = "192.0.2.10";
    /// The service reads the rule from the Nix store only.
    pub fn policy(root: &Path, public: &str, vendor: &str) -> Result<(String, String)> {
        let denied = if vendor == "google" {
            "anthropic"
        } else {
            "google"
        };
        let body = public.split(' ').nth(1).context("key")?;
        let pin = format!("{:x}", Sha256::digest(STANDARD.decode(body)?));
        let text = format!(
            "version = 1\nenrollment_key_sha256 = \"{pin}\"\ndeny_vendors = [\"{denied}\"]\n[vendor.{vendor}]\nipv4_egress = \"{}\"\nrequire_network = \"ipv4_only_v1\"\n",
            Self::ADDRESS
        );
        let file = root.join("image-test-floor.toml");
        fs::write(&file, &text)?;
        let added = Command::new("nix-store").arg("--add").arg(&file).output()?;
        ensure!(
            added.status.success(),
            "{}",
            String::from_utf8_lossy(&added.stderr)
        );
        let path = String::from_utf8(added.stdout)?.trim().to_owned();
        // The service trusts only files of root.
        ensure!(
            std::os::unix::fs::MetadataExt::uid(&fs::metadata(&path)?) == 0,
            "in the mount of tools/warm.py root owns nothing: add this test to .config/nextest.toml"
        );
        Ok((
            path,
            format!("{:x}", Sha256::digest(&text)),
        ))
    }
    pub fn answer(&self, ping: &[u8]) -> Result<Option<String>> {
        let prefix = machine_link::FLOOR_PREFIX;
        let Some(nonce) = std::str::from_utf8(ping)?.strip_prefix(prefix) else {
            return Ok(None);
        };
        let now = clock::wall()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis();
        // The signature covers the fields in this order.
        let facts = format!(
            r#"{{"authorized":{{"anthropic":{},"google":{}}},"ipv4_egress":"{}","global_ipv6_route":false,"floor_file_digest":"{}","confinement_capable":true,"boot_id":"e2c77538-2aa4-46df-9642-540c4782d297","observed_at_ms":{now}}}"#,
            self.vendor == "anthropic",
            self.vendor == "google",
            Self::ADDRESS,
            self.digest
        );
        let proof = format!(r#"["{prefix}","{}","{nonce}",{facts}]"#, self.connection);
        let signature = json!(sign(&self.key, proof.as_bytes())?);
        Ok(Some(format!(
            r#"{prefix}{{"challenge":"{nonce}","facts":{facts},"signature":{signature}}}"#
        )))
    }
}
