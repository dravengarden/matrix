//! OpenSSH signature and fingerprint format from components/wire/src/machine_auth.rs
//! at 38ca607887ced36f5b2d875107a5973736addc23. Only public identities live here.
use super::{Config, access::Access, proof::challenge_proof_v3};
use anyhow::{Context, Result, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use machine_link::{Challenge, Error, Trust};
use machine_wire::{MachineEnrollRequest, MachineEnrollResponse, MachineHello};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};
use tempfile::NamedTempFile;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Identity {
    token_hash: String,
    public_key: String,
    encryption: String,
}

#[derive(Clone)]
pub(super) struct Keys {
    service: String,
    // One adopted Machine may keep the ID of the service it came from.
    kept: Option<(String, String)>,
    keygen: PathBuf,
    path: PathBuf,
    spent: PathBuf,
    allowed: BTreeMap<String, String>,
    lock: Arc<Mutex<()>>,
}

pub(super) fn digest(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

fn signing_key(key: &str) -> Result<Vec<u8>> {
    let blob = STANDARD.decode(
        key.strip_prefix("ssh-ed25519 ")
            .context("expected SSH public key")?,
    )?;
    ensure!(
        blob.len() == 51
            && blob.starts_with(b"\0\0\0\x0bssh-ed25519\0\0\0 ")
            && blob[19..].iter().any(|&b| b != 0),
        "invalid public key"
    );
    Ok(blob)
}

impl Keys {
    fn registry(cfg: &Config) -> PathBuf {
        let mut path = cfg.witness.as_os_str().to_owned();
        path.push(".machines");
        path.into()
    }
    pub fn initialize(cfg: &Config) -> Result<()> {
        let path = Self::registry(cfg);
        let dir = path.parent().context("missing identity directory")?;
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.write_all(b"{}")?;
        temp.as_file().sync_all()?;
        fs::create_dir(path.with_extension("spent"))?;
        temp.persist_noclobber(&path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    }
    pub fn open(cfg: &Config) -> Result<Self> {
        // Verification changes directory and clears PATH. Resolve the
        // packaged verifier once, before entering the proof directory.
        let path = std::env::var_os("PATH").context("missing PATH")?;
        let keygen = std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("ssh-keygen"))
            .find(|file| file.is_file())
            .context("missing ssh-keygen")?;
        let keys = Self {
            keygen,
            path: Self::registry(cfg),
            spent: Self::registry(cfg).with_extension("spent"),
            service: cfg.service_id.clone(),
            kept: cfg
                .execution
                .as_ref()
                .and_then(|t| Some((t.worker.clone(), t.worker_service.clone()?))),
            allowed: cfg.machines.clone(),
            lock: Arc::default(),
        };
        ensure!(
            keys.spent.symlink_metadata()?.is_dir(),
            "missing spent-token directory"
        );
        keys.read()?;
        ensure!(
            Command::new(&keys.keygen)
                .args(["-?"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok(),
            "missing ssh-keygen"
        );
        Ok(keys)
    }
    fn read(&self) -> Result<BTreeMap<String, Identity>> {
        ensure!(
            self.path.symlink_metadata()?.is_file(),
            "invalid identity registry"
        );
        Ok(serde_json::from_slice(&fs::read(&self.path)?)?)
    }
    fn add(&self, req: MachineEnrollRequest) -> Result<MachineEnrollResponse> {
        ensure!(!req.token.trim().is_empty(), "missing token");
        let token_hash = digest(&req.token);
        let (machine, _) = self
            .allowed
            .iter()
            .find(|(_, v)| **v == token_hash)
            .context("unrecognized token")?;
        let blob = signing_key(&req.public_key)?;
        let encryption = STANDARD.decode(&req.encryption_public_key)?;
        ensure!(
            encryption.len() == 32 && encryption.iter().any(|&b| b != 0),
            "invalid encryption key"
        );
        let _lock = self
            .lock
            .lock()
            .map_err(|_| anyhow::anyhow!("registry unavailable"))?;
        let mut entries = self.read()?;
        ensure!(
            !entries.contains_key(machine)
                && !entries
                    .values()
                    .any(|e| e.token_hash == token_hash || e.public_key == req.public_key),
            "already enrolled"
        );
        let marker = self.spent.join(&token_hash);
        entries.insert(
            machine.clone(),
            Identity {
                token_hash,
                public_key: req.public_key,
                encryption: req.encryption_public_key,
            },
        );
        // The journal owns the witness lock. Keep consumption outside a restored ledger.
        let dir = self.path.parent().context("missing identity directory")?;
        let mut temp = NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut temp, &entries)?;
        temp.as_file().sync_all()?;
        // Reserve permanently before publishing the key. A crash in between
        // requires a new token, even if the registry is later edited.
        File::create_new(marker)?.sync_all()?;
        File::open(&self.spent)?.sync_all()?;
        temp.persist(&self.path)?;
        File::open(dir)?.sync_all()?;
        Ok(MachineEnrollResponse {
            machine_id: machine.clone(),
            service_id: match &self.kept {
                Some((name, id)) if name == machine => id.clone(),
                _ => self.service.clone(),
            },
            display_name: machine.clone(),
            fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(blob))),
        })
    }

    pub fn check(&self, c: &Challenge, h: &MachineHello) -> Result<(Access, String)> {
        let entries = self.read()?;
        let id = entries.get(&h.machine_id).context("not enrolled")?;
        ensure!(
            self.allowed.contains_key(&h.machine_id)
                && h.challenge_id.as_ref() == Some(&c.id)
                && h.encryption_public_key.as_ref() == Some(&id.encryption),
            "identity mismatch"
        );
        signing_key(&id.public_key)?;
        let signature = h
            .challenge_signature
            .as_deref()
            .context("missing signature")?;
        ensure!(
            signature.len() <= 8192 && signature.starts_with("-----BEGIN SSH SIGNATURE-----"),
            "invalid signature"
        );
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("allowed"),
            format!("machine {}\n", id.public_key),
        )?;
        fs::write(dir.path().join("signature"), signature)?;
        let mut child = Command::new(&self.keygen)
            .current_dir(dir.path())
            .env_clear()
            .args([
                "-Y",
                "verify",
                "-f",
                "allowed",
                "-I",
                "machine",
                "-n",
                "cowboy-machine-v1",
                "-s",
                "signature",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("start Machine proof verifier")?;
        let written = child
            .stdin
            .take()
            .context("missing proof pipe")?
            .write_all(&challenge_proof_v3(&c.id, &c.nonce, c.expires_at_ms, h));
        ensure!(
            child.wait()?.success() && written.is_ok(),
            "invalid Machine proof"
        );
        let keys = self.clone();
        let machine = h.machine_id.clone();
        let enrolled = id.clone();
        Ok((
            Access(Arc::new(move || {
                keys.read()
                    .is_ok_and(|records| records.get(&machine) == Some(&enrolled))
            })),
            id.public_key.clone(),
        ))
    }
}

impl Trust for Keys {
    fn enroll(&mut self, request: MachineEnrollRequest) -> Result<MachineEnrollResponse, Error> {
        self.add(request).map_err(|_| Error::Untrusted)
    }
    // Link consumes its challenge before calling verify.
    fn verify(&mut self, c: &Challenge, h: &MachineHello) -> bool {
        self.check(c, h).is_ok()
    }
}
