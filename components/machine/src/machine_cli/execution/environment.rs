//! Resolve the project environment of a new execution keeper.
//!
//! The Controller selects it before preparation; without a selection the
//! defaults apply. The resolved value is written once beside the launch
//! contract and never changes for that keeper, so activation and later edits
//! affect new keepers only.

use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use super::Manager;
use crate::execution_environment::BindingV1;
use crate::execution_host::project_environment::{FILE, ProjectEnvironment, ToolchainKind};
use crate::execution_target_environment::check_selection;
use crate::machine_protocol::MachineWorkspace;
use crate::machine_protocol::execution::{Refusal, Response};
use crate::project_environment::{Refused, Selection, ToolchainChoice};

/// Selections waiting for their session's next keeper. The name is no session
/// ID, so a scan of the sessions beside it skips it.
const SELECTIONS: &str = ".selections";

/// Which enrolled workspaces get a project environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Activation {
    #[default]
    Off,
    All,
    Workspaces(Vec<String>),
    /// This Machine only runs Agents: it refuses every selection.
    RuntimeOnly,
}

impl std::str::FromStr for Activation {
    type Err = String;

    /// `off`, `all`, `runtime-only`, or a comma-separated list of workspace IDs.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "" | "off" => Ok(Self::Off),
            "all" => Ok(Self::All),
            "runtime-only" => Ok(Self::RuntimeOnly),
            list => {
                let ids: Vec<String> = list.split(',').map(|id| id.trim().to_owned()).collect();
                if ids
                    .iter()
                    .any(|id| matches!(id.as_str(), "" | "off" | "all" | "runtime-only"))
                {
                    return Err(
                        "expected off, all, runtime-only, or workspace IDs separated by commas"
                            .into(),
                    );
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
        let project = &binding.workspace.id;
        let selection =
            selected(directory, project)?.unwrap_or_else(|| Selection::default_for(project));
        store(directory, Path::new(&binding.workspace.cwd), &selection)
    }

    pub(super) fn covers(&self, workspace: &str) -> bool {
        match self {
            Self::Off | Self::RuntimeOnly => false,
            Self::All => true,
            Self::Workspaces(ids) => ids.iter().any(|id| id == workspace),
        }
    }

    /// Whether this Machine can give the workspace what it asks for. Asking
    /// for the defaults is always fine, except where nothing may run.
    fn check(&self, selection: &Selection) -> Result<(), Refused> {
        if *self == Self::RuntimeOnly {
            return Err(Refused::new(
                "project",
                "cannot have an environment here: this Machine only runs Agents",
            ));
        }
        if selection.overridden().is_empty() {
            return Ok(());
        }
        check_selection(selection)?;
        if !self.covers(&selection.project) {
            return Err(Refused::new(
                "project",
                "has project environments turned off on this Machine",
            ));
        }
        Ok(())
    }
}

impl Manager {
    /// Remember what the session's next keeper is started with. Preparation
    /// checks the workspace itself; a retained session may be recovered after
    /// its project left this Machine.
    pub(super) async fn select_environment(
        &self,
        session_id: &str,
        workspace_id: &str,
        selection: &Selection,
        workspaces: &[MachineWorkspace],
    ) -> Response {
        let reason = if self.configuration.is_none() {
            Refusal::Unavailable
        } else if !crate::execution_protocol::valid_operation_id(session_id)
            || selection.project != workspace_id
        {
            Refusal::InvalidRequest
        } else {
            if let Err(refused) = self.project_environments.check(selection) {
                return Response::EnvironmentRefused { refused };
            }
            if let Err(refused) = self
                .check_isolation(session_id, selection, workspaces)
                .await
            {
                return Response::EnvironmentRefused { refused };
            }
            let stored = if selection.overridden().is_empty() {
                forget(&self.root, session_id)
            } else {
                remember(&self.root, session_id, selection)
            };
            match stored {
                Ok(()) => return Response::EnvironmentSelected,
                Err(error) => {
                    tracing::warn!(%session_id, %error, "project environment selection not stored");
                    Refusal::PreparationFailed
                }
            }
        };
        Response::Refused { reason }
    }

    /// Answer a close; a session that is gone needs no selection any more.
    pub(super) fn ended(&self, session_id: &str, result: Result<(), Refusal>) -> Response {
        match result {
            Ok(()) => {
                let _ = forget(&self.root, session_id);
                self.forget_isolation(session_id);
                Response::Closed
            }
            Err(reason) => Response::Refused { reason },
        }
    }
}

fn selection_path(root: &Path, session_id: &str) -> PathBuf {
    root.join(SELECTIONS).join(format!("{session_id}.json"))
}

fn forget(root: &Path, session_id: &str) -> std::io::Result<()> {
    match std::fs::remove_file(selection_path(root, session_id)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn remember(root: &Path, session_id: &str, selection: &Selection) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    let path = selection_path(root, session_id);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root.join(SELECTIONS))?;
    write(&path, selection)
}

/// The selection for the keeper in `directory`. One that cannot be read fails
/// the start instead of running with other limits than the owner chose.
pub(super) fn selected(directory: &Path, project: &str) -> std::io::Result<Option<Selection>> {
    let (Some(root), Some(session_id)) = (
        directory.parent(),
        directory.file_name().and_then(std::ffi::OsStr::to_str),
    ) else {
        return Ok(None);
    };
    let bytes = match std::fs::read(selection_path(root, session_id)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let selection: Selection = serde_json::from_slice(&bytes)?;
    check_selection(&selection).map_err(std::io::Error::other)?;
    if selection.project != project {
        return Err(std::io::Error::other("selection of another project"));
    }
    Ok(Some(selection))
}

/// The environment a prepared worktree gets; `auto` uses its own flake when it
/// has one, else the host's tools.
fn resolve(worktree: &Path, selection: &Selection) -> ProjectEnvironment {
    let flake =
        selection.toolchain == ToolchainChoice::Auto && worktree.join("flake.nix").is_file();
    ProjectEnvironment {
        schema: 1,
        profile: selection.profile,
        toolchain: if flake {
            ToolchainKind::Nix
        } else {
            ToolchainKind::Host
        },
        resources: selection.limits(),
        env: selection.env.clone(),
        overridden: selection.overridden(),
    }
}

/// Let Nix collect what a stopped keeper held: its executor and project shell.
pub(super) fn release(directory: &Path) {
    let _ = std::fs::remove_file(directory.join("executor-root"));
    crate::execution_host::project_environment::release(directory);
}

/// Write the environment once; a repeated attempt keeps the first.
fn store(directory: &Path, worktree: &Path, selection: &Selection) -> std::io::Result<()> {
    let path = directory.join(FILE);
    if path.exists() {
        return Ok(());
    }
    write(&path, &resolve(worktree, selection))
}

/// Replace a private file as a whole.
pub(super) fn write(path: &Path, value: &impl serde::Serialize) -> std::io::Result<()> {
    let staged = path.with_extension("json.new");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&staged)?;
    serde_json::to_writer(&file, value)?;
    file.sync_all()?;
    std::fs::rename(staged, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Selection {
        Selection::default_for("matrix")
    }

    fn overrides() -> Selection {
        serde_json::from_value(serde_json::json!({
            "project": "matrix",
            "profile": "heavy-build",
            "resources": {"tasks_max": 512},
            "env": {"RUST_LOG": "info"},
        }))
        .unwrap()
    }

    #[test]
    fn auto_detects_the_flake_on_the_prepared_worktree() {
        let worktree = tempfile::tempdir().unwrap();
        let kind = |selection: &Selection| resolve(worktree.path(), selection).toolchain;
        assert_eq!(kind(&defaults()), ToolchainKind::Host);
        std::fs::write(worktree.path().join("flake.nix"), "{}").unwrap();
        assert_eq!(kind(&defaults()), ToolchainKind::Nix);
        let host = Selection {
            toolchain: ToolchainChoice::Host,
            ..defaults()
        };
        assert_eq!(kind(&host), ToolchainKind::Host);
    }

    #[test]
    fn a_stored_environment_is_frozen() {
        let (state, worktree) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        store(state.path(), worktree.path(), &defaults()).unwrap();
        std::fs::write(worktree.path().join("flake.nix"), "{}").unwrap();
        store(state.path(), worktree.path(), &overrides()).unwrap();
        let stored = std::fs::read_to_string(state.path().join(FILE)).unwrap();
        // Defaults keep the exact record of earlier releases.
        assert!(!stored.contains("env") && !stored.contains("overridden"));
        let stored: ProjectEnvironment = serde_json::from_str(&stored).unwrap();
        assert_eq!(stored.toolchain, ToolchainKind::Host);
    }

    #[test]
    fn a_selection_reaches_the_next_keeper_of_its_session_only() {
        let root = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let mut binding = crate::execution_environment::fixture().decode().unwrap();
        binding.managed = None;
        binding.workspace.id = "matrix".into();
        binding.workspace.cwd = worktree.path().display().to_string();
        remember(root.path(), "one", &overrides()).unwrap();
        let start = |session: &str, binding: &BindingV1| {
            let directory = root.path().join(session);
            std::fs::create_dir(&directory).unwrap();
            Activation::All.admit(&directory, binding)?;
            let bytes = std::fs::read(directory.join(FILE))?;
            Ok::<ProjectEnvironment, std::io::Error>(serde_json::from_slice(&bytes)?)
        };
        let stored = start("one", &binding).unwrap();
        assert_eq!(stored.resources.memory_mib, 40 * 1024);
        assert_eq!(stored.resources.tasks_max, 512);
        assert_eq!(stored.env["RUST_LOG"], "info");
        assert_eq!(
            stored.overridden,
            [
                "profile",
                "resources.memory_mib",
                "resources.tasks_max",
                "env.RUST_LOG"
            ]
        );
        assert!(start("two", &binding).unwrap().overridden.is_empty());
        // A replacement keeper keeps the choice until the session is gone.
        std::fs::remove_dir_all(root.path().join("one")).unwrap();
        assert_eq!(start("one", &binding).unwrap(), stored);
        forget(root.path(), "one").unwrap();
        forget(root.path(), "one").unwrap();
        // Never fall back silently from a selection that does not read.
        remember(root.path(), "three", &overrides()).unwrap();
        binding.workspace.id = "other".into();
        assert!(start("three", &binding).is_err());
        std::fs::write(selection_path(root.path(), "four"), "{}").unwrap();
        assert!(start("four", &binding).is_err());
    }

    #[test]
    fn runtime_only_machines_refuse_an_environment() {
        let refused = |activation: &str, selection: &Selection| {
            activation
                .parse::<Activation>()
                .unwrap()
                .check(selection)
                .map_err(|refused| refused.field)
        };
        for selection in [defaults(), overrides()] {
            assert!(refused("runtime-only", &selection).is_err());
            refused("all", &selection).unwrap();
            refused("matrix", &selection).unwrap();
        }
        // Turned off, only an explicit override has something to lose.
        refused("off", &defaults()).unwrap();
        assert_eq!(refused("off", &overrides()).unwrap_err(), "project");
        // Asking for nothing keeps working for every workspace ID in use.
        refused("all", &Selection::default_for(&"w".repeat(300))).unwrap();
        let mut invalid = overrides();
        invalid.resources.memory_mib = Some(1);
        assert_eq!(
            refused("all", &invalid).unwrap_err(),
            "resources.memory_mib"
        );
        // A Machine marked runtime-only stores nothing for a keeper either.
        assert!(!Activation::RuntimeOnly.covers("matrix"));
    }

    #[test]
    fn only_ordinary_keepers_of_an_activated_workspace_get_one() {
        let mut binding = crate::execution_environment::fixture().decode().unwrap();
        binding.managed = None;
        let admitted = |activation: &Activation, binding: &BindingV1| {
            let root = tempfile::tempdir().unwrap();
            let state = root.path().join("session");
            std::fs::create_dir(&state).unwrap();
            activation.admit(&state, binding).unwrap();
            state.join(FILE).exists()
        };
        assert!(!admitted(&Activation::Off, &binding));
        assert!(admitted(&Activation::All, &binding));
        binding.managed = serde_json::from_value(
            serde_json::json!({"parent_session_id": "parent", "profile": "read_only_v1"}),
        )
        .unwrap();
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
