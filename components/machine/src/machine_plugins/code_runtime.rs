//! Exact installed Code generations and Machine-owned agent admission.
use super::*;

impl MachinePluginStore {
    /// Attach Device policy before starting automatic Code lifecycle work.
    pub fn configure_code_maintenance(
        self: &std::sync::Arc<Self>,
        config: crate::config::Handle,
    ) -> Result<tokio::task::JoinHandle<()>> {
        self.use_device_config(config)?;
        Ok(self.code_runtimes.start_agent_maintenance())
    }

    pub async fn navigate_code_buffer(
        &self,
        invocation: CodeNavigationInvocation,
    ) -> Result<crate::machine_protocol::code_buffer_navigation::Snapshot> {
        self.code_runtimes.navigate(invocation).await
    }

    pub async fn synchronize_code_buffer(
        &self,
        invocation: CodeBufferSyncInvocation,
    ) -> Result<crate::machine_protocol::code_buffer_sync::Snapshot> {
        self.code_runtimes.synchronize(invocation).await
    }

    /// Resolve the selected Plugin by capability id, never a global server
    /// executable. Existing routes keep their immutable generation on uninstall.
    pub async fn code_request(
        &self,
        plugin_id: &str,
        payload: &serde_json::Value,
        legacy_socket: Option<&Path>,
    ) -> Result<serde_json::Value> {
        if matches!(
            plugin_id,
            "zed_post_edit" | crate::post_edit_inspect::POST_EDIT_WORKSPACE_ADAPTER
        ) {
            // R4-H1 / R5-H1 / R6-H1: Acquire the Machine-owned concurrency slot
            // before entering CodeRuntimeHost and scope it so any timed-out Unix
            // exchange retains the permit until adapter acknowledgment or exit.
            let slot = self.code_runtimes.try_acquire_post_edit_slot()?;
            return crate::machine_code_plugins::scope_post_edit_slot(
                slot,
                self.code_request_inner("zed", payload, legacy_socket),
            )
            .await;
        }
        self.code_request_inner(plugin_id, payload, legacy_socket)
            .await
    }

    async fn code_request_inner(
        &self,
        plugin_id: &str,
        payload: &serde_json::Value,
        legacy_socket: Option<&Path>,
    ) -> Result<serde_json::Value> {
        validate_plugin_id(plugin_id)?;
        let root = self.plugin_root(plugin_id);
        let active = read_link_name(&root.join("active")).map(|g| format!("sha256:{g}"));
        let selected_active = active.clone();
        let store = self.clone();
        let plugin_id_owned = plugin_id.to_owned();
        let legacy_socket_owned = legacy_socket.map(Path::to_path_buf);
        let select = move || {
            store.operations.ensure_unfenced(&plugin_id_owned)?;
            if let Some(digest) = selected_active {
                let (package, _, content) =
                    store.verified_plugin_generation(&plugin_id_owned, &digest)?;
                if let Some(plan) = store.code_launch_plan(&package, &digest, &content)? {
                    return Ok(CodeRuntimeSelection::Installed(plan));
                }
            }
            ensure!(
                !root.join(".code-runtime-owned-v2").exists(),
                "code-intelligence Plugin is not installed; legacy fallback is disabled"
            );
            Ok(CodeRuntimeSelection::Legacy(
                legacy_socket_owned.context("code-intelligence Plugin is not installed")?,
            ))
        };
        if payload["type"] == "acquireAgentBuffer" {
            return self
                .code_runtimes
                .acquire_agent(
                    plugin_id,
                    payload,
                    active.clone(),
                    crate::machine_code_plugins::CodeAgentResourcePolicy::from_config(
                        self.device_config.get(),
                    ),
                    select,
                )
                .await;
        }
        self.code_runtimes
            .request_active(plugin_id, payload, active.clone(), select)
            .await
    }
}
