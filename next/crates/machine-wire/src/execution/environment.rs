//! Protocol 81 subset adapted from Matrix 68e580ad7ad79c634f211474a3e522253b27a265.
use serde::{Deserialize, Serialize};

pub const EXECUTION_BINDING_SCHEMA: u16 = 1;
pub const EXECUTION_PROTOCOL: u16 = 1;
const MAX_BINDING_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingV1 {
    pub schema: u16,
    pub id: String,
    pub revision: u64,
    pub runtime: RuntimeLocation,
    pub environment: EnvironmentLocation,
    pub workspace: WorkspaceLocation,
    pub access: ExecutionAccess,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeLocation {
    pub machine_id: String,
    pub cwd: String,
}

/// A durable creation intent. It deliberately cannot decode as a runnable
/// binding: older readers and every ordinary launch path must fail closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparationV1 {
    pub schema: u16,
    pub phase: String,
    pub runtime: RuntimeLocation,
    pub machine_id: String,
    pub workspace_id: String,
    pub source_path: String,
    pub executor_digest: String,
}

impl PreparationV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != EXECUTION_BINDING_SCHEMA
            || self.phase != "preparing"
            || ![
                &self.runtime.machine_id,
                &self.machine_id,
                &self.workspace_id,
            ]
            .into_iter()
            .all(|value| valid_id(value))
            || self.runtime.machine_id == "local"
            || self.machine_id == "local"
            || self.runtime.machine_id == self.machine_id
            || !valid_path(&self.runtime.cwd)
            || !valid_path(&self.source_path)
            || !valid_digest(&self.executor_digest)
        {
            return Err("execution environment preparation is invalid");
        }
        Ok(())
    }

    pub fn accepts(&self, binding: &BindingV1) -> bool {
        self.validate().is_ok()
            && binding.validate().is_ok()
            && binding.runtime == self.runtime
            && binding.environment.machine_id == self.machine_id
            && binding.environment.executor_digest == self.executor_digest
            && binding.workspace.id == self.workspace_id
            && binding.workspace.source_path == self.source_path
            && binding.access == ExecutionAccess::Project
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentLocation {
    pub machine_id: String,
    /// Target-owned environment and process-lifetime identity, not a path or
    /// the upstream executor's build/provider identifier.
    pub id: String,
    pub incarnation: String,
    pub executor_digest: String,
    pub protocol: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceLocation {
    pub id: String,
    pub worktree_id: String,
    pub source_path: String,
    pub cwd: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionAccess {
    Project,
    Host,
}

impl BindingV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != EXECUTION_BINDING_SCHEMA
            || self.environment.protocol != EXECUTION_PROTOCOL
        {
            return Err("execution environment binding requires a supported protocol");
        }
        if self.revision == 0
            || ![
                &self.id,
                &self.runtime.machine_id,
                &self.environment.machine_id,
                &self.environment.id,
                &self.environment.incarnation,
                &self.workspace.id,
                &self.workspace.worktree_id,
            ]
            .into_iter()
            .all(|value| valid_id(value))
            || self.environment.machine_id == "local"
            || ![
                &self.runtime.cwd,
                &self.workspace.source_path,
                &self.workspace.cwd,
            ]
            .into_iter()
            .all(|value| valid_path(value))
            || !valid_digest(&self.environment.executor_digest)
            || self.string_bytes() > MAX_BINDING_BYTES
        {
            return Err("execution environment binding is invalid");
        }
        Ok(())
    }

    pub fn string_bytes(&self) -> usize {
        [
            &self.id,
            &self.runtime.machine_id,
            &self.runtime.cwd,
            &self.environment.machine_id,
            &self.environment.id,
            &self.environment.incarnation,
            &self.environment.executor_digest,
            &self.workspace.id,
            &self.workspace.worktree_id,
            &self.workspace.source_path,
            &self.workspace.cwd,
        ]
        .into_iter()
        .map(String::len)
        .sum()
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/".contains(&byte))
}

fn valid_path(value: &str) -> bool {
    value.starts_with('/')
        && value.len() <= 4096
        && !value.chars().any(char::is_control)
        && !value.split('/').any(|part| part == "." || part == "..")
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}
