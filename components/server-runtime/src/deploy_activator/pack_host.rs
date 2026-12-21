use super::*;
use crate::{
    actor_ledger::{LocalCas, ObjectRef},
    digest::hex_sha256,
};
use matrix_codeact_runtime::bluegreen_pool::SystemWorkerdSpawner;
use matrix_server_auth::netmap::PackOrigin;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
    time::Duration,
};
use tokio::runtime::Handle;

#[derive(Serialize, Deserialize)]
#[serde(remote = "PackOrigin")]
enum Origin {
    FirstParty,
    ThirdParty,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorPackArtifact {
    pub schema: String,
    pub generation_id: String,
    pub host_id: String,
    pub component_id: String,
    #[serde(with = "Origin")]
    pub origin: PackOrigin,
    pub capabilities: Vec<String>,
    pub memory_mb: u32,
    pub reader_version: u64,
    pub writer_version: Option<u64>,
    pub module_source: String,
    pub skills_manifest: String,
    pub mcp_bindings: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackReject {
    InvalidArtifact,
    TargetMismatch,
    UntrustedProvenance,
    UndeclaredAuthority,
}

impl std::fmt::Display for PackReject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for PackReject {}

impl ActorPackArtifact {
    /// Derive the requested authority only. The host still inspects the exact bytes.
    pub fn parse_manifest(bytes: &[u8], component: &str) -> Result<PackManifest> {
        Ok(Self::parse(bytes, component)?.manifest())
    }

    fn parse(bytes: &[u8], component: &str) -> Result<Self> {
        let pack: Self = serde_json::from_slice(bytes).map_err(|error| {
            tracing::debug!(%error, "invalid actor pack JSON");
            PackReject::InvalidArtifact
        })?;
        ensure!(pack.component_id == component, PackReject::TargetMismatch);
        ensure!(
            pack.schema == "dravengarden.matrix.actor-pack/v1"
                && !pack.module_source.trim().is_empty(),
            PackReject::InvalidArtifact
        );
        ensure!(
            pack.writer_version.is_none_or(|w| w <= pack.reader_version),
            PackReject::InvalidArtifact
        );
        let mut seen = std::collections::BTreeSet::new();
        for name in &pack.capabilities {
            ensure!(
                !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || b"-_.:".contains(&b))
                    && seen.insert(name),
                PackReject::InvalidArtifact
            );
        }
        pack.generation().validate(3584).map_err(|error| {
            tracing::debug!(%error, "invalid actor pack generation");
            PackReject::InvalidArtifact
        })?;
        Ok(pack)
    }
    fn generation(&self) -> PoolGenerationSpec {
        PoolGenerationSpec {
            generation_id: self.generation_id.clone(),
            bundle_cas_digest: hex_sha256(self.module_source.as_bytes()),
            skills_manifest_cas_digest: hex_sha256(self.skills_manifest.as_bytes()),
            mcp_bindings_cas_digest: hex_sha256(self.mcp_bindings.as_bytes()),
            memory_mb: self.memory_mb,
            drain_timeout: Duration::from_secs(15),
            preflight_timeout: Duration::from_secs(15),
            extra_args: vec![],
        }
    }
    fn manifest(&self) -> PackManifest {
        PackManifest::Pack {
            origin: self.origin,
            kind: PackKind::TypeScriptActor,
            capabilities: self.capabilities.iter().cloned().collect(),
        }
    }
}

/// Digests supplied by the host's authenticated release channel, never by
/// a deployment request. An empty set trusts no first-party claims.
pub struct PackProvenance {
    pub first_party_digests: BTreeSet<String>,
}

// Fail closed on unknown binding shapes. Each entry must either name its
// authority explicitly or use a recognized tool/skill name.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct Entry {
    name: String,
    tool: String,
    binding: String,
    capability: String,
    capabilities: Vec<String>,
    required_capabilities: Vec<String>,
    tools: Vec<Entry>,
    bindings: Vec<Entry>,
    skills: Vec<Entry>,
}

impl Entry {
    fn check(&self, declared: &[String]) -> Result<()> {
        for required in self
            .capabilities
            .iter()
            .chain(&self.required_capabilities)
            .chain(std::iter::once(&self.capability).filter(|s| !s.is_empty()))
        {
            ensure!(declared.contains(required), PackReject::UndeclaredAuthority);
        }
        let explicit = !self.capability.is_empty()
            || !self.capabilities.is_empty()
            || !self.required_capabilities.is_empty();
        for name in [&self.name, &self.tool, &self.binding] {
            if name.is_empty() {
                continue;
            }
            ensure!(
                explicit || name == "read" || declared.contains(name),
                PackReject::UndeclaredAuthority
            );
            let normalized = name.to_ascii_lowercase().replace('_', "-");
            for privileged in ["secret", "deploy", "custody", "netmap", "host-admin"] {
                if normalized.contains(privileged) {
                    ensure!(
                        declared.iter().any(|c| c == privileged),
                        PackReject::UndeclaredAuthority
                    );
                }
            }
        }
        for entry in self.tools.iter().chain(&self.bindings).chain(&self.skills) {
            entry.check(declared)?;
        }
        Ok(())
    }
}

fn check_manifest(raw: &str, declared: &[String]) -> Result<()> {
    if raw.trim_start().starts_with('[') {
        for entry in serde_json::from_str::<Vec<Entry>>(raw)? {
            entry.check(declared)?;
        }
    } else {
        ensure!(
            raw.trim_start().starts_with('{'),
            PackReject::InvalidArtifact
        );
        serde_json::from_str::<Entry>(raw)?.check(declared)?;
    }
    Ok(())
}

struct WorkerPin {
    spawner: Arc<SystemWorkerdSpawner>,
    digest: String,
    memory_mb: u32,
}

impl Drop for WorkerPin {
    fn drop(&mut self) {
        self.spawner.unregister_worker(&self.digest, self.memory_mb);
    }
}

struct Publication {
    artifact: ObjectRef,
    _parts: [ObjectRef; 3],
    worker: Option<WorkerPin>,
}

#[derive(Default)]
struct Installed {
    dataset_floor: u64,
    installed_writer: Option<u64>,
    active: Option<Publication>,
    lkg: Option<Publication>,
}

/// The trusted state directory is dedicated to one deployment store.
pub struct LocalPackDeployHost {
    cas: Arc<LocalCas>,
    spawner: Arc<SystemWorkerdSpawner>,
    handle: Handle,
    pack_store_dir: PathBuf,
    provenance: PackProvenance,
    installed: BTreeMap<(String, String), Installed>,
    staged: Option<Publication>,
}

impl LocalPackDeployHost {
    pub fn new(
        cas: Arc<LocalCas>,
        spawner: Arc<SystemWorkerdSpawner>,
        handle: Handle,
        pack_store_dir: PathBuf,
        provenance: PackProvenance,
    ) -> Self {
        Self {
            cas,
            spawner,
            handle,
            pack_store_dir,
            provenance,
            installed: BTreeMap::new(),
            staged: None,
        }
    }

    fn verified(&self, bytes: &[u8], component: &str) -> Result<ActorPackArtifact> {
        let pack = ActorPackArtifact::parse(bytes, component)?;
        ensure!(
            pack.origin != PackOrigin::FirstParty
                || self
                    .provenance
                    .first_party_digests
                    .contains(&hex_sha256(bytes)),
            PackReject::UntrustedProvenance
        );
        check_manifest(&pack.skills_manifest, &pack.capabilities)?;
        check_manifest(&pack.mcp_bindings, &pack.capabilities)?;
        Ok(pack)
    }

    fn persist(&self, bytes: &[u8]) -> Result<()> {
        let dir = &self.pack_store_dir;
        match fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => File::open(dir.join(".."))?.sync_all()?,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => ensure!(
                fs::symlink_metadata(dir)?.is_dir(),
                "invalid pack directory"
            ),
            Err(e) => return Err(e.into()),
        }
        let temp = dir.join(format!(".trial-{:032x}", rand::random::<u128>()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        let result = (|| -> Result<()> {
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::rename(&temp, dir.join(hex_sha256(bytes)))?;
            File::open(dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    fn read_accepted(&self, digest: &str) -> Result<Vec<u8>> {
        ensure!(
            digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid artifact digest"
        );
        let bytes = match fs::read(self.pack_store_dir.join(digest)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let bytes = self.cas.read(digest)?;
                self.persist(&bytes)?;
                bytes
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            hex_sha256(&bytes) == digest,
            "accepted artifact digest mismatch"
        );
        Ok(bytes)
    }

    fn prune(&self, digest: &str) {
        if self.installed.values().any(|i| {
            i.active
                .iter()
                .chain(&i.lkg)
                .any(|p| p.artifact.digest() == digest)
        }) {
            return;
        }
        let path = self.pack_store_dir.join(digest);
        if let Err(error) =
            fs::remove_file(path).and_then(|()| File::open(&self.pack_store_dir)?.sync_all())
        {
            tracing::warn!(%error, "failed to prune retired pack");
        }
    }

    fn publish(&self, bytes: &[u8], pack: &ActorPackArtifact) -> Result<Publication> {
        Ok(Publication {
            artifact: self.cas.stage(bytes)?,
            worker: None,
            _parts: [
                self.cas.stage(pack.module_source.as_bytes())?,
                self.cas.stage(pack.skills_manifest.as_bytes())?,
                self.cas.stage(pack.mcp_bindings.as_bytes())?,
            ],
        })
    }
}

impl DeployHost for LocalPackDeployHost {
    fn accepted_artifact(&self, host: &str, component: &str) -> Result<Option<Vec<u8>>> {
        self.installed
            .get(&(host.into(), component.into()))
            .and_then(|installed| installed.active.as_ref())
            .map(|active| self.read_accepted(active.artifact.digest()))
            .transpose()
    }

    fn inspect(&self, host: &str, component: &str, artifact: &[u8]) -> Result<Candidate> {
        let pack = self.verified(artifact, component)?;
        ensure!(pack.host_id == host, PackReject::TargetMismatch);
        let current = self.installed.get(&(host.into(), component.into()));
        Ok(Candidate {
            manifest: pack.manifest(),
            generation: Some(pack.generation()),
            dataset_floor: current.map_or(0, |i| i.dataset_floor),
            reader_version: pack.reader_version,
            installed_writer: current.and_then(|i| i.installed_writer),
            writer_version: pack.writer_version,
        })
    }
    fn bundle_digest(&self, artifact: &[u8]) -> Result<String> {
        let pack: ActorPackArtifact = serde_json::from_slice(artifact)?;
        Ok(hex_sha256(pack.module_source.as_bytes()))
    }
    fn is_lkg(&self, request: &DeployAuthorizationRequest) -> bool {
        self.installed
            .get(&(request.target_host_id.clone(), request.component_id.clone()))
            .and_then(|i| i.lkg.as_ref())
            .is_some_and(|p| p.artifact.digest() == request.artifact_digest)
    }
    fn trial(&mut self, component: &str, artifact: &[u8], _: TrialMode) -> Result<()> {
        let pack = self.verified(artifact, component)?;
        self.discard_trial(false);
        let mut pins = self.publish(artifact, &pack)?;
        let digest = hex_sha256(pack.module_source.as_bytes());
        self.handle.block_on(self.spawner.register_worker(
            digest.clone(),
            pack.module_source,
            pack.memory_mb,
        ))?;
        pins.worker = Some(WorkerPin {
            spawner: self.spawner.clone(),
            digest,
            memory_mb: pack.memory_mb,
        });
        self.persist(artifact)?;
        self.staged = Some(pins);
        Ok(())
    }
    fn discard_trial(&mut self, uncertain: bool) {
        if let Some(pins) = self.staged.take()
            && !uncertain
        {
            self.prune(pins.artifact.digest());
        }
    }
    fn advance_floor(&mut self, accepted: &AcceptedReleaseRecord) -> Result<()> {
        let key = (
            accepted.target_host_id.clone(),
            accepted.component_id.clone(),
        );
        let digest = &accepted.artifact_digest;
        let bytes = self.read_accepted(digest)?;
        let pack = ActorPackArtifact::parse(&bytes, &accepted.component_id)?;
        ensure!(
            pack.host_id == accepted.target_host_id && pack.manifest() == accepted.manifest,
            "invalid accepted pack"
        );
        let pins = match self.staged.take() {
            Some(pins) if pins.artifact.digest() == digest => pins,
            _ => self.publish(&bytes, &pack)?,
        };
        let current = self.installed.entry(key).or_default();
        current.dataset_floor = current
            .dataset_floor
            .max(pack.writer_version.unwrap_or_default());
        current.installed_writer = current.installed_writer.max(pack.writer_version);
        if current
            .active
            .as_ref()
            .is_some_and(|p| p.artifact.digest() == digest)
        {
            // Relaunching an accepted release after reopen attaches a new
            // worker registration but does not rotate the fallback.
            if pins.worker.is_some() {
                current.active = Some(pins);
            }
            return Ok(());
        }
        let old = current.active.replace(pins);
        let retired = if current
            .lkg
            .as_ref()
            .is_some_and(|p| p.artifact.digest() == digest)
        {
            current.lkg = None;
            old
        } else {
            std::mem::replace(&mut current.lkg, old)
        };
        if let Some(retired) = retired {
            self.prune(retired.artifact.digest());
        }
        Ok(())
    }
}
