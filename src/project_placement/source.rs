//! Which Machines host projects and which run Providers, as edited by the owner,
//! and where that is kept.
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Disabled,
    Local,
    Remote,
    #[default]
    Either,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub agent_mode: Mode,
    pub hosts_projects: bool,
    /// None permits any enrolled target; an empty set permits none.
    pub remote_targets: Option<Vec<String>>,
}

impl Policy {
    /// Runs no Provider and hosts no project.
    fn closed() -> Self {
        Self {
            agent_mode: Mode::Disabled,
            hosts_projects: false,
            remote_targets: Some(Vec::new()),
        }
    }
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            agent_mode: Mode::Either,
            hosts_projects: true,
            remote_targets: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    pub schema: u16,
    pub revision: String,
    pub default_runtime_machine_id: Option<String>,
    pub machines: BTreeMap<String, Policy>,
    /// The placement existed and cannot be found. It allows nothing.
    #[serde(skip)]
    pub lost: bool,
}

impl Configuration {
    /// A new installation: every Machine may do everything.
    pub fn bootstrap(default_runtime_machine_id: Option<String>) -> Self {
        Self {
            schema: 1,
            revision: "bootstrap".into(),
            default_runtime_machine_id,
            machines: BTreeMap::new(),
            lost: false,
        }
    }

    /// The placement that `found` holds. Only a new installation allows
    /// everything; a lost placement allows nothing.
    pub(super) fn read(
        found: Found,
        default_runtime_machine_id: Option<String>,
    ) -> anyhow::Result<Self> {
        let value = match found {
            Found::New => Self::bootstrap(default_runtime_machine_id),
            Found::Text(text) => serde_json::from_slice(&text)?,
            Found::Lost => Self {
                revision: "lost".into(),
                lost: true,
                ..Self::bootstrap(None)
            },
        };
        ensure!(
            value.schema == 1 && !value.revision.is_empty(),
            "invalid project placement configuration"
        );
        Ok(value)
    }

    pub fn policy(&self, machine: &str) -> Policy {
        if self.lost {
            return Policy::closed();
        }
        self.machines.get(machine).cloned().unwrap_or_default()
    }

    pub fn allows(&self, runtime: &str, target: &str) -> bool {
        let policy = self.policy(runtime);
        if !self.policy(target).hosts_projects {
            return false;
        }
        if runtime == target {
            return matches!(policy.agent_mode, Mode::Local | Mode::Either);
        }
        matches!(policy.agent_mode, Mode::Remote | Mode::Either)
            && policy
                .remote_targets
                .as_ref()
                .is_none_or(|targets| targets.iter().any(|id| id == target))
    }
}

/// What a source has of the placement.
pub enum Found {
    /// Nothing was ever saved here: a new installation.
    New,
    Text(Vec<u8>),
    /// It was saved and is gone. Never the same as [`Found::New`].
    Lost,
}

/// Where the placement is kept.
pub trait Source: Send + Sync {
    fn read(&self) -> anyhow::Result<Found>;
    /// Replace the revision `previous` by `value`.
    fn write(&self, previous: &str, value: &Configuration) -> anyhow::Result<()>;
    /// What is stored, if the outcome of the last write is not known.
    fn after_doubt(&self) -> anyhow::Result<Option<Found>> {
        Ok(None)
    }
}

/// `project-placement.json`. A missing file is a new installation.
pub struct File(pub(super) PathBuf);

impl File {
    pub fn in_directory(directory: &Path) -> Self {
        Self(directory.join("project-placement.json"))
    }
}

impl Source for File {
    fn read(&self) -> anyhow::Result<Found> {
        match std::fs::read(&self.0) {
            Ok(text) => Ok(Found::Text(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Found::New),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&self, _: &str, value: &Configuration) -> anyhow::Result<()> {
        crate::owned_json::write(&self.0, value)
    }
}

pub struct Store {
    /// Held during a whole edit. Readers never wait for it.
    pub(super) source: parking_lot::Mutex<Box<dyn Source>>,
    value: parking_lot::Mutex<Configuration>,
    default_runtime_machine_id: Option<String>,
}

impl Store {
    pub fn new(
        directory: &Path,
        default_runtime_machine_id: Option<String>,
    ) -> anyhow::Result<Self> {
        Self::open(
            Box::new(File::in_directory(directory)),
            default_runtime_machine_id,
        )
    }

    pub fn open(
        source: Box<dyn Source>,
        default_runtime_machine_id: Option<String>,
    ) -> anyhow::Result<Self> {
        let value = Configuration::read(source.read()?, default_runtime_machine_id.clone())?;
        Ok(Self {
            source: parking_lot::Mutex::new(source),
            value: parking_lot::Mutex::new(value),
            default_runtime_machine_id,
        })
    }

    pub fn snapshot(&self) -> Configuration {
        self.value.lock().clone()
    }

    pub fn update(
        &self,
        expected_revision: &str,
        machine: String,
        policy: Policy,
        preferred: bool,
    ) -> anyhow::Result<Configuration> {
        let source = self.source.lock();
        if let Some(found) = source.after_doubt()? {
            let stored = Configuration::read(found, self.default_runtime_machine_id.clone())?;
            *self.value.lock() = stored;
        }
        let current = self.snapshot();
        // An edit would replace every other rule with the default, which allows all.
        ensure!(!current.lost, "the project placement is lost");
        ensure!(
            current.revision == expected_revision,
            "Machine policies changed; reload before saving"
        );
        let mut next = current;
        next.machines.insert(machine.clone(), policy);
        if preferred {
            next.default_runtime_machine_id = Some(machine);
        } else if next.default_runtime_machine_id.as_ref() == Some(&machine) {
            next.default_runtime_machine_id = None;
        }
        next.revision = format!("placement-{:032x}", rand::random::<u128>());
        source.write(expected_revision, &next)?;
        *self.value.lock() = next.clone();
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Gone(Arc<AtomicUsize>);

    impl Source for Gone {
        fn read(&self) -> anyhow::Result<Found> {
            Ok(Found::Lost)
        }

        fn write(&self, _: &str, _: &Configuration) -> anyhow::Result<()> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    #[test]
    fn a_lost_placement_allows_nothing_and_cannot_be_edited() {
        let writes = Arc::new(AtomicUsize::new(0));
        let store = Store::open(Box::new(Gone(Arc::clone(&writes))), Some("ovh".into())).unwrap();
        let lost = store.snapshot();
        assert!(lost.lost);
        assert_eq!(lost.default_runtime_machine_id, None);
        for runtime in ["ovh", "hawk"] {
            assert!(!lost.policy(runtime).hosts_projects);
            for target in ["ovh", "hawk"] {
                assert!(!lost.allows(runtime, target));
            }
        }
        for revision in ["lost", "bootstrap"] {
            let error = store
                .update(revision, "ovh".into(), Policy::default(), true)
                .unwrap_err();
            assert_eq!(error.to_string(), "the project placement is lost");
        }
        assert_eq!(writes.load(Ordering::Relaxed), 0);
        assert!(store.snapshot().lost);
    }

    #[test]
    fn a_missing_file_is_a_new_installation_and_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let new = Store::new(dir.path(), Some("ovh".into()))
            .unwrap()
            .snapshot();
        assert!(!new.lost && new.allows("ovh", "ovh") && new.allows("ovh", "hawk"));
    }
}
