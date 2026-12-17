//! Preparation using the exact keeper's or colocated Machine's observed
//! CLI identity, never a caller's command.
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};

use super::{
    ConnectionToken, MachineControl, NativeMcpLaunchPlan, NativeMcpLaunchPreparation,
    ProcessProfile,
};
use crate::execution_environment::{BindingV1, ColocatedBindingV1};
use crate::execution_protocol::{
    AGENT_CLI_INITIALIZATION_KEY, Command, Executor, Response as KeeperResponse, Scope,
};
use crate::machine_protocol::execution::{Action, Request, Response};

pub struct NativeMcpSessionPreparation {
    launch: NativeMcpLaunchPreparation,
    identity: ExecutionIdentity,
    connection: ConnectionToken,
}

enum ExecutionIdentity {
    Split {
        binding: BindingV1,
        cli: Executor,
    },
    Colocated(ColocatedBindingV1),
    /// No execution binding: the session runs in its Machine's own workspace.
    Local,
}

impl NativeMcpSessionPreparation {
    pub fn plan(&self) -> &NativeMcpLaunchPlan {
        self.launch.plan()
    }
    pub fn binding(&self) -> Option<&BindingV1> {
        match &self.identity {
            ExecutionIdentity::Split { binding, .. } => Some(binding),
            ExecutionIdentity::Colocated(_) | ExecutionIdentity::Local => None,
        }
    }
    pub fn cli(&self) -> Option<&Executor> {
        match &self.identity {
            ExecutionIdentity::Split { cli, .. } => Some(cli),
            ExecutionIdentity::Colocated(_) | ExecutionIdentity::Local => None,
        }
    }
    /// This checks execution identity only; it never substitutes for live policy.
    pub fn is_current(&self, control: &MachineControl, binding: &BindingV1) -> bool {
        self.binding() == Some(binding) && control.is_current(&self.connection)
    }

    pub fn is_current_colocated(
        &self,
        control: &MachineControl,
        binding: &ColocatedBindingV1,
    ) -> bool {
        matches!(&self.identity, ExecutionIdentity::Colocated(current) if current == binding)
            && control.is_current(&self.connection)
    }

    /// The caller's placement check covers the session, workspace and cwd.
    pub fn is_current_local(&self, control: &MachineControl) -> bool {
        matches!(self.identity, ExecutionIdentity::Local) && control.is_current(&self.connection)
    }
}

impl MachineControl {
    /// Live policy remains the caller's obligation before and after this await.
    /// The returned owner retains receipts and the execution identity observed here.
    pub async fn prepare_session_native_mcp(
        self: &Arc<Self>,
        connection: &ConnectionToken,
        binding: BindingV1,
        profiles: Vec<ProcessProfile>,
    ) -> Result<NativeMcpSessionPreparation> {
        binding.validate().map_err(anyhow::Error::msg)?;
        super::plan::validate_profiles(connection, &profiles)?;
        ensure!(binding.managed.is_none(), "managed MCP launch denied");
        for profile in &profiles {
            ensure!(
                profile.service_id == self.service.as_str()
                    && profile.execution_machine == binding.environment.machine_id
                    && profile.runtime_machine == binding.runtime.machine_id
                    && profile.workspace_id == binding.workspace.id,
                "MCP policy and execution identity differ"
            );
        }
        let response = self
            .execution_request_on_connection(
                connection,
                Request {
                    service_id: self.service.as_str().into(),
                    machine_id: connection.machine_id().into(),
                    action: Action::Call {
                        session_id: profiles[0].session_id.clone(),
                        binding: Box::new(binding.clone()),
                        command: Command::Describe,
                    },
                },
            )
            .await
            .map_err(anyhow::Error::msg)?;
        let cli = observed_cli(response, &binding)?;
        let launch = self
            .prepare_native_mcp_plan(connection, &cli, profiles)
            .await?;
        ensure!(
            self.is_current(connection),
            "MCP execution connection changed"
        );
        Ok(NativeMcpSessionPreparation {
            launch,
            identity: ExecutionIdentity::Split { binding, cli },
            connection: connection.clone(),
        })
    }

    pub async fn prepare_colocated_session_native_mcp(
        self: &Arc<Self>,
        connection: &ConnectionToken,
        binding: ColocatedBindingV1,
        profiles: Vec<ProcessProfile>,
    ) -> Result<NativeMcpSessionPreparation> {
        binding.validate().map_err(anyhow::Error::msg)?;
        super::plan::validate_profiles(connection, &profiles)?;
        for profile in &profiles {
            ensure!(
                profile.service_id == self.service.as_str()
                    && profile.session_id == binding.pending.session_id
                    && profile.runtime_machine == binding.pending.machine_id
                    && profile.execution_machine == binding.pending.machine_id
                    && profile.workspace_id == binding.workspace.id,
                "MCP policy and colocated execution identity differ"
            );
        }
        let launch = self
            .prepare_colocated_native_mcp_plan(connection, profiles)
            .await?;
        ensure!(
            self.is_current(connection),
            "MCP execution connection changed"
        );
        Ok(NativeMcpSessionPreparation {
            launch,
            identity: ExecutionIdentity::Colocated(binding),
            connection: connection.clone(),
        })
    }
}

impl MachineControl {
    /// A session without an execution binding: one Machine is both its runtime
    /// and its execution target, and reports its own CLI like a colocated one.
    pub async fn prepare_local_session_native_mcp(
        self: &Arc<Self>,
        connection: &ConnectionToken,
        profiles: Vec<ProcessProfile>,
    ) -> Result<NativeMcpSessionPreparation> {
        super::plan::validate_profiles(connection, &profiles)?;
        for profile in &profiles {
            ensure!(
                profile.service_id == self.service.as_str()
                    && profile.runtime_machine == profile.execution_machine,
                "MCP policy and local execution identity differ"
            );
        }
        let launch = self
            .prepare_colocated_native_mcp_plan(connection, profiles)
            .await?;
        ensure!(
            self.is_current(connection),
            "MCP execution connection changed"
        );
        Ok(NativeMcpSessionPreparation {
            launch,
            identity: ExecutionIdentity::Local,
            connection: connection.clone(),
        })
    }
}

fn observed_cli(response: Response, binding: &BindingV1) -> Result<Executor> {
    let Response::Call {
        response:
            KeeperResponse::Ready {
                scope,
                initialization,
                ..
            },
    } = response
    else {
        anyhow::bail!("MCP execution keeper is not ready");
    };
    ensure!(
        scope == Scope::from_binding(binding),
        "MCP execution incarnation changed"
    );
    let value = initialization
        .get(AGENT_CLI_INITIALIZATION_KEY)
        .context("keeper has no pinned CLI identity")?;
    let cli: Executor =
        serde_json::from_value(value.clone()).context("invalid keeper CLI identity")?;
    crate::execution_protocol::agent_cli_directory(&cli).map_err(anyhow::Error::msg)?;
    Ok(cli)
}

#[cfg(test)]
mod tests;
