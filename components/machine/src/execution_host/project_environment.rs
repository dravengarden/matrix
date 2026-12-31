//! The project environment one keeper was started with: its limits, its
//! toolchain and what an agent may read about both.
//!
//! The Machine resolves it before the keeper starts and stores it beside the
//! launch contract. Without that file a keeper behaves exactly as before.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::limits::Limits;
use super::process_tree::Trees;
use super::toolchain::{Launch, Toolchain};
use crate::execution_protocol::LaunchContract;
use crate::project_environment::Profile;

/// The file beside `contract.json`.
pub const FILE: &str = "environment.json";
/// Key of the live environment in the keeper's initialization.
pub const INITIALIZATION_KEY: &str = "matrixEnvironment";
/// Asks whether the kernel killed part of one process tree for lack of memory.
pub const OUT_OF_MEMORY_METHOD: &str = "matrix/outOfMemory";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolchainKind {
    Host,
    Nix,
}

/// The effective environment of one keeper, fixed for its lifetime.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectEnvironment {
    pub schema: u16,
    pub profile: Profile,
    pub toolchain: ToolchainKind,
    pub resources: Limits,
    /// Set for agent commands, like the toolchain.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Fields the project's document changes from their defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overridden: Vec<String>,
}

/// Read from the state directory, not yet applied.
struct Admitted(ProjectEnvironment);

/// Limits applied; the toolchain has not started.
pub(super) struct Enforced {
    environment: ProjectEnvironment,
    #[cfg(target_os = "linux")]
    workload: std::io::Result<super::limits::Workload>,
}

pub(super) struct Active {
    enforced: Enforced,
    toolchain: Option<Result<Arc<Toolchain>>>,
    /// With the host's tools, the script that sets the project's variables.
    variables: Option<Result<PathBuf>>,
    #[cfg(target_os = "linux")]
    isolated: bool,
}

/// Read the stored environment and apply its limits. Call before the keeper
/// starts any child: they stay outside the workload together with the keeper.
pub(super) fn enforce(state_dir: &Path, contract: &LaunchContract) -> Result<Option<Enforced>> {
    Ok(Admitted::read(state_dir, contract)?.map(Admitted::enforce))
}

/// The trees every start joins, and the environment with its toolchain begun.
pub(super) fn activate(
    enforced: Option<Enforced>,
    state_dir: &Path,
    contract: &LaunchContract,
    view: Option<u32>,
) -> (Trees, Option<Active>) {
    match enforced {
        Some(enforced) => {
            let mut trees = enforced.trees();
            let active = enforced.activate(state_dir, contract, &mut trees, view);
            (trees, Some(active))
        }
        None => (Trees::for_keeper(contract.managed.is_some()), None),
    }
}

/// Let Nix collect the project shell of a keeper that is gone.
pub fn release(state_dir: &Path) {
    let directory = state_dir.join(super::toolchain::DIRECTORY);
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with("profile") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl Admitted {
    fn read(state_dir: &Path, contract: &LaunchContract) -> Result<Option<Self>> {
        let path = state_dir.join(FILE);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("reading the project environment"),
        };
        ensure!(
            metadata.is_file() && metadata.mode() & 0o077 == 0 && metadata.len() <= 256 * 1024,
            "invalid project environment file"
        );
        // A read-only managed child keeps its own, narrower environment.
        ensure!(
            contract.managed.is_none(),
            "a managed environment has no project environment"
        );
        let environment: ProjectEnvironment = serde_json::from_slice(&std::fs::read(&path)?)
            .context("invalid project environment")?;
        ensure!(
            environment.schema == 1,
            "unsupported project environment schema"
        );
        environment.resources.validate()?;
        Ok(Some(Self(environment)))
    }

    fn enforce(self) -> Enforced {
        Enforced {
            #[cfg(target_os = "linux")]
            workload: super::limits::Workload::establish(self.0.resources).inspect_err(|error| {
                tracing::warn!(
                    event_name = signal_codes::SignalCode::MatrixExecutionLimitsUnavailable.as_str(),
                    %error,
                    "workload limits are unavailable; only the unit's own limit applies"
                );
            }),
            environment: self.0,
        }
    }
}

impl Enforced {
    fn trees(&self) -> Trees {
        #[cfg(target_os = "linux")]
        if let Ok(workload) = &self.workload {
            return Trees::within(workload);
        }
        Trees::own()
    }

    fn activate(
        self,
        state_dir: &Path,
        contract: &LaunchContract,
        trees: &mut Trees,
        view: Option<u32>,
    ) -> Active {
        let toolchain = (self.environment.toolchain == ToolchainKind::Nix).then(|| {
            let launch = Launch {
                environment: contract.environment.clone(),
                agent_cli: contract
                    .agent_cli
                    .as_ref()
                    .and_then(|cli| crate::execution_protocol::agent_cli_directory(cli).ok())
                    .map(str::to_owned),
                cgroup: std::env::current_exe()
                    .ok()
                    .and_then(|helper| Some((helper, trees.admit_project_shell()?))),
                view: std::env::current_exe().ok().zip(view),
                nix: PathBuf::from("nix"),
                variables: self.environment.env.clone(),
            };
            let worktree = Path::new(&contract.binding.workspace.cwd);
            Toolchain::start(state_dir, worktree, launch)
        });
        let variables = (toolchain.is_none() && !self.environment.env.is_empty())
            .then(|| super::toolchain::publish_variables(state_dir, &self.environment.env));
        Active {
            enforced: self,
            toolchain,
            variables,
            #[cfg(target_os = "linux")]
            isolated: view.is_some(),
        }
    }
}

impl Active {
    /// The keeper stops: end an evaluation or hook still running.
    pub(super) fn stop(&self) {
        if let Some(Ok(toolchain)) = &self.toolchain {
            toolchain.stop();
        }
    }

    /// What the environment is now, within a few hundred bytes.
    pub(super) fn describe(&self) -> Value {
        let environment = &self.enforced.environment;
        let mut value = json!({
            "schema": 1,
            "profile": environment.profile,
            "toolchain": match &self.toolchain {
                None if matches!(self.variables, Some(Err(_))) => json!({
                    "kind": "host",
                    "state": "failed",
                    "reason": "the project's variables could not be published",
                }),
                None => json!({"kind": "host", "state": "active"}),
                Some(Ok(toolchain)) => toolchain.describe(),
                Some(Err(_)) => json!({
                    "kind": "nix",
                    "state": "failed",
                    "reason": "the activation files could not be created",
                }),
            },
            "resources": {"enforced": false},
        });
        if let Some(Ok(toolchain)) = &self.toolchain {
            value["activation"] = json!(toolchain.activation());
        }
        if let Some(Ok(script)) = &self.variables {
            value["activation"] = json!(script);
        }
        if !environment.overridden.is_empty() {
            value["overridden"] = json!(environment.overridden);
        }
        #[cfg(target_os = "linux")]
        if let Ok(workload) = &self.enforced.workload {
            value["resources"] = json!({
                "enforced": true,
                "memory_mib": workload.limits.memory_mib,
                "cpu_weight": workload.limits.cpu_weight,
                "tasks_max": workload.limits.tasks_max,
                "memory_peak_mib": workload.peak_mib(),
                "out_of_memory_kills": workload.kills(),
                // An isolated session's builds run under its own limit.
                "outside": if self.isolated {
                    json!(["nix-daemon"])
                } else {
                    json!(["nix-daemon", "shared build slice"])
                },
            });
        }
        value
    }
}

impl super::Host {
    pub(super) fn described_initialization(&self) -> Value {
        let mut initialization = self.initialization.clone();
        if let Some(object) = initialization.as_object_mut() {
            // Only the keeper may make this claim, never the executor.
            object.remove(INITIALIZATION_KEY);
            if let Some(project) = &self.project {
                object.insert(INITIALIZATION_KEY.to_owned(), project.describe());
            }
        }
        initialization
    }

    /// Kernel evidence about one process's tree; `event` is null without any.
    pub(super) fn out_of_memory(&self, params: &Value) -> Value {
        let Some(process) = super::process_tree::process_id(params) else {
            return json!({"error": {"code": -32602, "message": "processId is required"}});
        };
        let kills = self.trees.lock().out_of_memory(process);
        #[cfg(target_os = "linux")]
        if let Some(Ok(workload)) = self.project.as_ref().map(|p| &p.enforced.workload) {
            return json!({"result": {"event": super::limits::out_of_memory(
                kills,
                workload.limits.memory_mib,
                workload.peak_mib(),
            )}});
        }
        let _ = kills;
        json!({"result": {"event": null}})
    }
}
