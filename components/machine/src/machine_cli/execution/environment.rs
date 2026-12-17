//! Resolve the project environment of a new execution keeper.
//!
//! The value is written once beside the launch contract and never changes for
//! that keeper, so activation affects new sessions only.

use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use crate::execution_environment::BindingV1;
use crate::execution_host::limits::Limits;
use crate::execution_host::project_environment::{
    FILE, Profile, ProjectEnvironment, ToolchainKind,
};

/// Which enrolled workspaces get a project environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Activation {
    #[default]
    Off,
    All,
    Workspaces(Vec<String>),
}

impl std::str::FromStr for Activation {
    type Err = String;

    /// `off`, `all`, or a comma-separated list of workspace IDs.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "" | "off" => Ok(Self::Off),
            "all" => Ok(Self::All),
            list => {
                let ids: Vec<String> = list.split(',').map(|id| id.trim().to_owned()).collect();
                if ids
                    .iter()
                    .any(|id| id.is_empty() || id == "off" || id == "all")
                {
                    return Err("expected off, all, or workspace IDs separated by commas".into());
                }
                Ok(Self::Workspaces(ids))
            }
        }
    }
}

impl Activation {
    /// Store the environment of a keeper about to start, when its workspace has
    /// one; a replacement after recovery is a new keeper too. A managed child's
    /// environment is read-only and stays as it is.
    pub(super) fn admit(&self, directory: &Path, binding: &BindingV1) -> std::io::Result<()> {
        if binding.managed.is_some() || !self.covers(&binding.workspace.id) {
            return Ok(());
        }
        store(directory, Path::new(&binding.workspace.cwd))
    }

    fn covers(&self, workspace: &str) -> bool {
        match self {
            Self::Off => false,
            Self::All => true,
            Self::Workspaces(ids) => ids.iter().any(|id| id == workspace),
        }
    }
}

/// What a profile asks for; the keeper lowers it to fit its unit.
fn resources(profile: Profile) -> Limits {
    Limits {
        memory_mib: match profile {
            Profile::Standard => 24 * 1024,
            Profile::HeavyBuild => 40 * 1024,
        },
        cpu_weight: 100,
        tasks_max: 32_768,
    }
}

/// The default environment of a prepared worktree: its own flake when it has
/// one, else the host's tools.
fn resolve(worktree: &Path) -> ProjectEnvironment {
    let profile = Profile::Standard;
    ProjectEnvironment {
        schema: 1,
        profile,
        toolchain: if worktree.join("flake.nix").is_file() {
            ToolchainKind::Nix
        } else {
            ToolchainKind::Host
        },
        resources: resources(profile),
    }
}

/// Let Nix collect what a stopped keeper held: its executor and project shell.
pub(super) fn release(directory: &Path) {
    let _ = std::fs::remove_file(directory.join("executor-root"));
    crate::execution_host::project_environment::release(directory);
}

/// Write the environment once; a repeated attempt keeps the first.
fn store(directory: &Path, worktree: &Path) -> std::io::Result<()> {
    let path = directory.join(FILE);
    if path.exists() {
        return Ok(());
    }
    let staged = directory.join("environment.json.new");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&staged)?;
    serde_json::to_writer(&file, &resolve(worktree))?;
    file.sync_all()?;
    std::fs::rename(staged, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_detects_the_flake_on_the_prepared_worktree() {
        let worktree = tempfile::tempdir().unwrap();
        assert_eq!(resolve(worktree.path()).toolchain, ToolchainKind::Host);
        std::fs::write(worktree.path().join("flake.nix"), "{}").unwrap();
        assert_eq!(resolve(worktree.path()).toolchain, ToolchainKind::Nix);
    }

    #[test]
    fn a_stored_environment_is_frozen() {
        let (state, worktree) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        store(state.path(), worktree.path()).unwrap();
        std::fs::write(worktree.path().join("flake.nix"), "{}").unwrap();
        store(state.path(), worktree.path()).unwrap();
        let stored: ProjectEnvironment =
            serde_json::from_slice(&std::fs::read(state.path().join(FILE)).unwrap()).unwrap();
        assert_eq!(stored.toolchain, ToolchainKind::Host);
        assert!(resources(Profile::HeavyBuild).validate().is_ok());
    }

    #[test]
    fn only_ordinary_keepers_of_an_activated_workspace_get_one() {
        let mut binding = crate::execution_environment::fixture().decode().unwrap();
        binding.managed = None;
        let admitted = |activation: &Activation, binding: &BindingV1| {
            let state = tempfile::tempdir().unwrap();
            activation.admit(state.path(), binding).unwrap();
            state.path().join(FILE).exists()
        };
        assert!(!admitted(&Activation::Off, &binding));
        assert!(admitted(&Activation::All, &binding));
        binding.managed = Some(crate::execution_environment::ManagedBindingV1 {
            parent_session_id: "parent".into(),
            profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
        });
        assert!(!admitted(&Activation::All, &binding));
    }

    #[test]
    fn activation_is_off_unless_named() {
        assert!(!Activation::default().covers("matrix"));
        assert!("all".parse::<Activation>().unwrap().covers("matrix"));
        let some: Activation = "matrix, columbus".parse().unwrap();
        assert!(some.covers("columbus") && !some.covers("cardea"));
        assert!("matrix,all".parse::<Activation>().is_err());
        assert!("matrix,".parse::<Activation>().is_err());
    }
}
