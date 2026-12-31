//! Release and cache layout follow Matrix 68e580ad7ad79c634f211474a3e522253b27a265.
//! Inputs are immutable directories. The separate host grant pins all three files.
use crate::Result;
use actor_contract::{Manifest, decode};
use base64::{Engine, engine::general_purpose::STANDARD};
use machine_wire::{DesiredPlugin, MAX_FRAME_BYTES, PlatformTarget, PluginKind};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    id: String,
    publisher: String,
    public_key: String,
    rights: Vec<String>,
    manifest_sha256: String,
    program_sha256: String,
    release_sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Program {
    publisher: String,
    release: String,
    pub method: String,
    pub portable_schema: String,
    #[serde(default)]
    pub portable_fingerprint: Option<String>,
    pub projection_schema: String,
}

pub struct Package {
    pub(crate) manifest: Manifest,
    pub(crate) program: Program,
    pub(crate) desired: DesiredPlugin,
    pub(crate) identity: [String; 3],
}

fn read(path: &Path, max: usize) -> Result<Vec<u8>> {
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= max as u64)
    {
        return Err("input: expected bounded regular file");
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(max as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "input: read failed")?;
    if bytes.len() > max {
        return Err("input: too large");
    }
    Ok(bytes)
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
fn token(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && id != "."
        && id != ".."
}
fn hex(d: &str) -> Result<&str> {
    d.strip_prefix("sha256:")
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        .ok_or("digest: expected lowercase SHA-256")
}
fn check_body(encoded: &str, expected: &str) -> Result<()> {
    if encoded.is_empty()
        || digest(
            &STANDARD
                .decode(encoded)
                .map_err(|_| "invalid package encoding")?,
        ) != expected
    {
        return Err("package digest mismatch");
    }
    Ok(())
}

impl Policy {
    /// The host supplies this path independently of the provider directory.
    pub fn load(path: &Path) -> Result<Self> {
        decode(&read(path, 65536)?).map_err(|_| "policy: invalid grant")
    }
    pub fn check(&self, dir: &Path) -> Result<Package> {
        let bytes = read(&dir.join("manifest.json"), 1048576)?;
        let manifest: Manifest = decode(&bytes).map_err(|_| "manifest: invalid contract")?;
        if manifest.contract_version != "1"
            || manifest.id != self.id
            || !token(&self.id)
            || manifest.settings_schema != "{}"
            || !manifest.actors.is_empty()
            || manifest.machine_program.as_deref() != Some("program.json")
        {
            return Err("manifest: expected program-only plugin for contract 1");
        }
        if !manifest
            .requested_rights
            .iter()
            .all(|r| self.rights.contains(r))
        {
            return Err("manifest: ungranted right");
        }
        let spec = read(&dir.join("program.json"), 65536)?;
        let program: Program = decode(&spec).map_err(|_| "program: invalid descriptor")?;
        if program.publisher != self.publisher
            || !token(&self.publisher)
            || program.release != "release.json"
            || ![
                &program.method,
                &program.portable_schema,
                &program.projection_schema,
            ]
            .iter()
            .all(|s| token(s))
        {
            return Err("program: invalid release or publisher");
        }
        if let Some(pin) = &program.portable_fingerprint {
            hex(pin)?;
        }
        let release = read(&dir.join(&program.release), MAX_FRAME_BYTES)?;
        let identity = [digest(&bytes), digest(&spec), digest(&release)];
        if identity
            != [
                self.manifest_sha256.clone(),
                self.program_sha256.clone(),
                self.release_sha256.clone(),
            ]
        {
            return Err("policy: unapproved files");
        }
        let desired: DesiredPlugin =
            serde_json::from_slice(&release).map_err(|_| "release: invalid Machine package")?;
        let r = &desired.release;
        let body = self
            .public_key
            .strip_prefix("ssh-ed25519 ")
            .ok_or("publisher key type")?;
        if !STANDARD
            .decode(body)
            .is_ok_and(|b| b.len() == 51 && b.starts_with(b"\0\0\0\x0bssh-ed25519\0\0\0\x20"))
            || desired.publisher_public_key != self.public_key
            || r.publisher != self.publisher
            || r.signature.is_empty()
            || r.plugin_id != manifest.id
            || r.plugin_version != manifest.version
            || r.plugin_kind != PluginKind::AgentProvider
            || !(1..=9).contains(&r.release_schema)
        {
            return Err("release: publisher or generation mismatch");
        }
        hex(&r.artifact_digest)?;
        check_body(&desired.package_base64, &r.package_digest)?;
        match (&desired.host_bundle_base64, &r.host_bundle_digest) {
            (Some(data), Some(hash)) => check_body(data, hash)?,
            (None, None) => (),
            _ => return Err("release: incomplete host bundle"),
        }
        Ok(Package {
            manifest,
            program,
            desired,
            identity,
        })
    }
}

impl Package {
    pub fn desired(&self) -> &DesiredPlugin {
        &self.desired
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    pub fn allows(&self, right: &str) -> bool {
        self.manifest.requested_rights.iter().any(|r| r == right)
    }

    /// The credential contract that every Machine accepts: the schema of the
    /// bundle, that of its files, and the pinned fingerprint without the
    /// recipes that only sign in natively. None without that pin.
    pub fn portable(&self) -> Option<[&str; 3]> {
        let p = &self.program;
        let pin = p.portable_fingerprint.as_deref()?;
        Some([&p.portable_schema, &p.projection_schema, pin])
    }

    /// A key-only package has no native-only method to strip. As in
    /// Pending::seal, its signed full fingerprint is the portable one.
    pub fn key_schemas(&self) -> Option<[&str; 2]> {
        let p = &self.program;
        (p.method == "api-key" && p.portable_fingerprint.is_none())
            .then_some([&p.portable_schema, &p.projection_schema])
    }

    /// Only for an offline, dedicated state tree. Components are addressed by
    /// hex digest in the staging directory. Never follow a URL from a release.
    pub fn preload(&self, state: &Path, source: &Path, target: &PlatformTarget) -> Result<()> {
        let r = &self.desired.release;
        if !r.supported_platforms.contains(target) {
            return Err("unsupported platform");
        }
        let mut sets = r
            .runtime_artifacts
            .iter()
            .filter(|a| a.os == target.os && a.architecture == target.architecture);
        let set = sets.next().ok_or("missing runtime")?;
        if sets.next().is_some() || set.components.is_empty() || set.components.len() > 64 {
            return Err("ambiguous or empty runtime");
        }
        if !state.is_absolute() || state.canonicalize().ok().as_deref() != Some(state) {
            return Err("expected existing canonical state directory");
        }
        private_dir(state)?;
        for name in ["plugins", "plugins/trust", "artifact-cache"] {
            private_dir(&state.join(name))?;
        }
        let path = state
            .join("plugins/trust")
            .join(format!("{}.pub", r.publisher));
        let key = self.desired.publisher_public_key.as_bytes();
        publish(&path, key, &digest(key), 1024)?;
        for component in &set.components {
            let hash = &component.artifact_digest;
            let name = hex(hash)?;
            let bytes = read(&source.join(name), 512 << 20)?;
            publish(
                &state.join("artifact-cache").join(name),
                &bytes,
                hash,
                512 << 20,
            )?;
        }
        Ok(())
    }
}

fn private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if !path.try_exists().map_err(|_| "directory lookup")? {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(|_| "create private directory")?;
    }
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.permissions().mode() & 0o077 == 0)
    {
        return Err("expected private directory");
    }
    Ok(())
}

fn publish(path: &Path, bytes: &[u8], hash: &str, max: usize) -> Result<()> {
    if digest(bytes) != hash {
        return Err("runtime digest mismatch");
    }
    if path.try_exists().map_err(|_| "cache lookup")? {
        if !path.metadata().is_ok_and(|m| m.permissions().readonly())
            || digest(&read(path, max)?) != hash
        {
            return Err("existing pin differs");
        }
        return Ok(());
    }
    let stage = path.with_extension("partial");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o400)
        .open(&stage)
        .map_err(|_| "cache staging")?;
    let result = file
        .write_all(bytes)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::hard_link(&stage, path));
    fs::remove_file(stage).map_err(|_| "cache cleanup")?;
    result.map_err(|_| "cache publish")
}
