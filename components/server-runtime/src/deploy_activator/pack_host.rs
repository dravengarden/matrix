use super::*;
use crate::{
    actor_ledger::{LocalCas, ObjectRef},
    digest::hex_sha256,
};
use matrix_codeact_runtime::bluegreen_pool::SystemWorkerdSpawner;
use matrix_server_auth::netmap::PackOrigin;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};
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

impl ActorPackArtifact {
    fn parse(bytes: &[u8], component: &str) -> Result<Self> {
        let pack: Self = serde_json::from_slice(bytes)?;
        ensure!(
            pack.schema == "dravengarden.matrix.actor-pack/v1"
                && pack.component_id == component
                && !pack.module_source.trim().is_empty(),
            "invalid actor pack"
        );
        ensure!(
            pack.writer_version.is_none_or(|w| w <= pack.reader_version),
            "writer exceeds reader"
        );
        let mut seen = std::collections::BTreeSet::new();
        for name in &pack.capabilities {
            ensure!(
                !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || b"-_.:".contains(&b))
                    && seen.insert(name),
                "invalid capability"
            );
        }
        pack.generation().validate(3584)?;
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

struct Publication {
    artifact: ObjectRef,
    _parts: [ObjectRef; 3],
}

#[derive(Default)]
struct Installed {
    dataset_floor: u64,
    installed_writer: Option<u64>,
    active: Option<Publication>,
    lkg: Option<Publication>,
}

/// Supply trusted local release artifacts. Origin is a provenance assertion
/// from that input, not evidence authenticated by the JSON parser.
pub struct LocalPackDeployHost {
    cas: Arc<LocalCas>,
    spawner: Arc<SystemWorkerdSpawner>,
    handle: Handle,
    installed: BTreeMap<(String, String), Installed>,
    staged: Option<Publication>,
}

impl LocalPackDeployHost {
    pub fn new(cas: Arc<LocalCas>, spawner: Arc<SystemWorkerdSpawner>, handle: Handle) -> Self {
        Self {
            cas,
            spawner,
            handle,
            installed: BTreeMap::new(),
            staged: None,
        }
    }
    fn publish(&self, bytes: &[u8], pack: &ActorPackArtifact) -> Result<Publication> {
        Ok(Publication {
            artifact: self.cas.stage(bytes)?,
            _parts: [
                self.cas.stage(pack.module_source.as_bytes())?,
                self.cas.stage(pack.skills_manifest.as_bytes())?,
                self.cas.stage(pack.mcp_bindings.as_bytes())?,
            ],
        })
    }
}

impl DeployHost for LocalPackDeployHost {
    fn inspect(&self, host: &str, component: &str, artifact: &[u8]) -> Result<Candidate> {
        let pack = ActorPackArtifact::parse(artifact, component)?;
        ensure!(pack.host_id == host, "wrong pack host");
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
        let pack = ActorPackArtifact::parse(artifact, component)?;
        let pins = self.publish(artifact, &pack)?;
        self.handle.block_on(self.spawner.register_worker(
            hex_sha256(pack.module_source.as_bytes()),
            pack.module_source,
            pack.memory_mb,
        ))?;
        self.staged = Some(pins);
        Ok(())
    }
    fn advance_floor(&mut self, accepted: &AcceptedReleaseRecord) -> Result<()> {
        let key = (
            accepted.target_host_id.clone(),
            accepted.component_id.clone(),
        );
        let digest = &accepted.artifact_digest;
        if self
            .installed
            .get(&key)
            .and_then(|i| i.active.as_ref())
            .is_some_and(|p| p.artifact.digest() == digest)
        {
            return Ok(());
        }
        // On reopen, the durable acceptance points to the full artifact in CAS.
        let bytes = self.cas.read(digest)?;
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
        current.lkg = current.active.replace(pins);
        Ok(())
    }
}
