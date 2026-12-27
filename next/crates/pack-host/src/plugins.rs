//! Immutable directory snapshots. Only publication and pinning take the map lock.
//! No durable item or attempt belongs to this catalog.
use crate::{Host, Limits, Pack, Runtime, Sample, contract, runtime::MAX_BUNDLE};
use actor_contract::{Manifest, Proposal};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
    sync::{Arc, RwLock},
};
use tokio::sync::Mutex;

const CONTRACT: &str = "1";

/// Review and grant the exact digest outside the Pack. Installation never
/// reopens a path after checking the bytes.
pub struct Directory {
    manifest: Manifest,
    digest: String,
    pack: Option<Pack>,
}

impl Directory {
    pub fn read(path: &Path) -> Result<Self> {
        ensure!(
            path.symlink_metadata()?.is_dir(),
            "expected plugin directory"
        );
        let mut files = BTreeMap::new();
        let mut remaining = MAX_BUNDLE;
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            ensure!(
                files.len() < 34 && entry.file_type()?.is_file(),
                "expected bounded regular files"
            );
            let name = entry
                .file_name()
                .into_string()
                .ok()
                .context("invalid filename")?;
            let mut bytes = Vec::new();
            fs::File::open(entry.path())?
                .take(remaining as u64 + 1)
                .read_to_end(&mut bytes)?;
            remaining = remaining
                .checked_sub(bytes.len())
                .context("oversized directory")?;
            files.insert(name, bytes);
        }
        // Lengths distinguish file boundaries even for arbitrary binary content.
        let mut hash = Sha256::new();
        for (name, bytes) in &files {
            for data in [name.as_bytes(), bytes.as_slice()] {
                hash.update((data.len() as u64).to_be_bytes());
                hash.update(data);
            }
        }
        let digest = format!("{:x}", hash.finalize());
        let raw = files.remove("manifest.json").context("missing manifest")?;
        ensure!(raw.len() <= 1 << 20, "oversized manifest");
        let manifest = contract::manifest(&raw)?;
        ensure!(
            manifest.contract_version == CONTRACT,
            "unsupported contract version {}",
            manifest.contract_version
        );
        for names in [&manifest.actors, &manifest.requested_rights] {
            ensure!(
                names.iter().collect::<BTreeSet<_>>().len() == names.len(),
                "duplicate manifest entry"
            );
        }
        let pack = if manifest.actors.is_empty() {
            ensure!(
                manifest.machine_program.is_some() && files.is_empty(),
                "missing actor or external program"
            );
            None
        } else {
            let code = files
                .remove("index.ts")
                .or_else(|| files.remove("index.js"))
                .context("missing entry")?;
            let mut modules = BTreeMap::new();
            for (name, bytes) in files {
                let key = name.strip_suffix(".wasm").context("unexpected file")?;
                modules.insert(key.to_owned(), bytes);
            }
            Some(Pack {
                source: String::from_utf8(code)?,
                modules,
            })
        };
        Ok(Self {
            manifest,
            digest,
            pack,
        })
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
}

struct Slot {
    manifest: Manifest,
    digest: String,
    host: Option<Mutex<Host>>,
}

/// Keep this pin through the native commit. It grants no effect authority.
pub struct Pinned(Arc<Slot>);

impl Pinned {
    pub fn manifest(&self) -> &Manifest {
        &self.0.manifest
    }
    pub fn digest(&self) -> &str {
        &self.0.digest
    }

    pub async fn turn(&self, actor: &str, input: &[u8]) -> Result<Proposal> {
        Ok(self.evaluate(actor, input).await?.1)
    }

    pub(crate) fn check_actor(&self, actor: &str) -> Result<()> {
        ensure!(
            self.0.manifest.actors.iter().any(|a| a == actor),
            "undeclared actor"
        );
        Ok(())
    }

    pub(crate) async fn evaluate(&self, actor: &str, input: &[u8]) -> Result<(String, Proposal)> {
        self.check_actor(actor)?;
        let host = self.0.host.as_ref().context("no Pack")?;
        let mut host = host.try_lock().context("Pack busy")?;
        host.turn(input).await
    }

    pub async fn restart(&self) -> Result<()> {
        let host = self.0.host.as_ref().context("no Pack")?;
        let mut host = host.try_lock().context("Pack busy")?;
        host.restart().await
    }
}

#[derive(Default)]
pub struct Catalog {
    slots: RwLock<BTreeMap<String, Arc<Slot>>>,
    pub(crate) lanes: crate::lanes::Lanes,
}

impl Catalog {
    /// Runtime grants must come from native policy for the approved digest.
    /// Supply the current digest to replace, or None to add. Reinstall a
    /// retained directory with fresh grants and replay to go back.
    pub async fn install(
        &self,
        directory: Directory,
        approved: &str,
        current: Option<&str>,
        mut runtime: Runtime,
        limits: Limits,
        samples: &[Sample],
    ) -> Result<()> {
        let Directory {
            manifest,
            digest,
            pack,
        } = directory;
        ensure!(digest == approved, "unapproved plugin digest");
        for right in &manifest.requested_rights {
            ensure!(
                runtime.rights.contains_key(right),
                "ungranted right {right}"
            );
        }
        runtime
            .rights
            .retain(|kind, _| manifest.requested_rights.contains(kind));
        let host = if let Some(pack) = pack {
            Some(Mutex::new(
                Host::start(runtime, limits, pack, samples).await?,
            ))
        } else {
            ensure!(samples.is_empty(), "no actor to replay");
            None
        };
        let id = manifest.id.clone();
        let next = Arc::new(Slot {
            manifest,
            digest,
            host,
        });
        self.change(&id, current, Some(next))
    }

    pub fn pin(&self, id: &str) -> Result<Pinned> {
        let slots = self
            .slots
            .read()
            .map_err(|_| anyhow::anyhow!("catalog unavailable"))?;
        Ok(Pinned(slots.get(id).context("plugin unavailable")?.clone()))
    }

    pub fn remove(&self, id: &str, current: &str) -> Result<()> {
        self.change(id, Some(current), None)
    }

    fn change(&self, id: &str, current: Option<&str>, next: Option<Arc<Slot>>) -> Result<()> {
        let mut slots = self
            .slots
            .write()
            .map_err(|_| anyhow::anyhow!("catalog unavailable"))?;
        let old = slots.get(id);
        ensure!(
            old.map(|slot| slot.digest.as_str()) == current,
            "plugin version changed"
        );
        ensure!(
            old.is_none_or(|slot| Arc::strong_count(slot) == 1),
            "plugin is pinned"
        );
        let retired = if let Some(next) = next {
            slots.insert(id.to_owned(), next)
        } else {
            slots.remove(id)
        };
        drop(slots);
        drop(retired);
        Ok(())
    }
}
