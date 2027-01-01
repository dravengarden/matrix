//! Mixed-generation command admission.
use crate::machine_protocol::*;

impl SealedProviderAuth {
    fn delivery_protocol(&self) -> u16 {
        if self.action == ProviderAuthAction::Apply
            && crate::provider_account::MACHINE_PINNED_CUSTODY_PROVIDERS
                .contains(&self.provider_id.as_str())
        {
            PINNED_CUSTODY_PROTOCOL_VERSION
        } else if self.provider_id == "antigravity" && !self.account_id.is_default() {
            ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION
        } else if self.envelope_schema >= 2 || !self.account_id.is_default() {
            PROVIDER_ACCOUNT_PROTOCOL_VERSION
        } else {
            3
        }
    }
}

impl MachineCommand {
    /// Old Machines may still negotiate an earlier wire version. Keep the
    /// capability check beside the tagged command so the Controller never
    /// sends a Service-auth or Provider-lifecycle message an older peer could
    /// deserialize incorrectly.
    #[must_use]
    #[allow(clippy::too_many_lines)] // One exhaustive table keeps mixed-generation admission auditable.
    pub fn minimum_protocol(&self) -> u16 {
        match self {
            // A Machine rolled back below the era fence may still be
            // queried and aborted, but never advanced.
            Self::AdvanceSessionAgent { .. } => DIRECT_ERA_FENCE_PROTOCOL_VERSION,
            Self::QuerySessionAgent { .. }
            | Self::AbortSessionAgentAdvance { .. }
            | Self::AttestExistingColocated { .. } => SESSION_AGENTS_PROTOCOL_VERSION,
            Self::QueryWorkerExit { worker, .. } if worker.agent_no.unwrap_or(1) != 1 => {
                SESSION_AGENTS_PROTOCOL_VERSION
            }
            Self::PrepareNativeBinding { binding, .. }
                if binding.stopped.request.agent_no.unwrap_or(1) != 1 =>
            {
                SESSION_AGENTS_PROTOCOL_VERSION
            }
            Self::IdleRenewal { .. } => portable_usage::PORTABLE_RENEWAL_PROTOCOL_VERSION,
            Self::ExportNativeLogin { .. } => ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION,
            Self::QueryAccountAdmission { .. } | Self::StopAccountAdmission { .. } => {
                SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION
            }
            Self::McpTransport { .. }
            | Self::Browser { .. }
            | Self::MemoryRelay { .. }
            | Self::MemoryRelayReply { .. } => self.relay_protocol(),
            Self::BackgroundCommand { .. } => BACKGROUND_COMMANDS_PROTOCOL_VERSION,
            Self::Workflow { .. } => WORKFLOWS_PROTOCOL_VERSION,
            Self::CollectNativeUsage { .. }
            | Self::ConsumeNativeReset { .. }
            | Self::CollectPortableUsage { .. }
            | Self::ConsumePortableReset { .. }
            | Self::RenewPortableCredential { .. }
            | Self::TranslatePortableBlocks { .. }
            | Self::AccountSandboxFence { .. }
            | Self::AccountSandboxRemove { .. }
            | Self::PrepareColocatedWorkspace { .. }
            | Self::PurgeNativeConversation { .. }
            | Self::BeginNativeLogin { .. }
            | Self::QueryNativeProfile { .. }
            | Self::NativeLogout { .. }
            | Self::QueryLoginStop { .. }
            | Self::QueryWorkerExit { .. }
            | Self::PrepareNativeBinding { .. }
            | Self::CancelLoginRequest { .. } => self.named_account_protocol(),
            Self::ApplyProviderAuth { envelope, .. } => envelope.delivery_protocol(),
            Self::BeginLogin {
                provider,
                account_id,
                ..
            } if provider == "antigravity" && !account_id.is_default() => {
                ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION
            }
            Self::BeginLogin { account_id, .. }
            | Self::FinalizeProviderAuthCandidate { account_id, .. }
                if !account_id.is_default() =>
            {
                PROVIDER_ACCOUNT_PROTOCOL_VERSION
            }
            Self::Execution { request, .. } => execution_protocol(&request.action),
            Self::AdapterRequest { adapter, .. } if adapter == session_code::ADAPTER => {
                session_code::PROTOCOL_VERSION
            }
            Self::AdapterRequest { adapter, .. } if adapter == code_observer::ADAPTER => {
                code_observer::PROTOCOL_VERSION
            }
            Self::Projects { .. } => PROJECT_REGISTRY_PROTOCOL_VERSION,
            Self::ManagedCallReply { .. } => MANAGED_CALL_PROTOCOL_VERSION,
            // Only a carried root identity needs the newer Machine. Ordinary
            // adapter traffic keeps its original floor below.
            Self::AdapterRequest {
                workspace_incarnation: Some(_),
                ..
            } => CODE_WORKSPACE_ROOT_IDENTITY_PROTOCOL_VERSION,
            Self::CodeBufferNavigation { .. } => CODE_BUFFER_NAVIGATION_PROTOCOL_VERSION,
            Self::CodeBufferSync { .. } => CODE_BUFFER_SYNC_PROTOCOL_VERSION,
            Self::QueryTelemetryRecoveryAudit { .. } => TELEMETRY_RECOVERY_AUDIT_PROTOCOL_VERSION,
            Self::ExportBoundTelemetry { .. } => TELEMETRY_BOUND_EXPORT_PROTOCOL_VERSION,
            Self::RecoverTelemetryBinding { .. } | Self::QueryTelemetryRecovery { .. } => {
                TELEMETRY_BINDING_RECOVERY_PROTOCOL_VERSION
            }
            Self::QueryTelemetryBinding { step, .. } if step.schema == 1 => {
                TELEMETRY_BINDING_OBSERVATION_PROTOCOL_VERSION
            }
            Self::CommitTelemetryBinding { .. } | Self::QueryTelemetryBinding { .. } => {
                TELEMETRY_BINDING_COMMIT_PROTOCOL_VERSION
            }
            Self::ObservePluginInstallation { .. }
            | Self::InstallPluginStep { .. }
            | Self::QueryPluginInstallStep { .. } => PLUGIN_INSTALL_ATTEMPT_PROTOCOL_VERSION,
            Self::QueryPluginUninstallRecovery { .. } => {
                PLUGIN_RECOVERY_OBSERVATION_PROTOCOL_VERSION
            }
            Self::UninstallPluginStep { step, .. }
            | Self::QueryPluginUninstallStep { step, .. } => {
                if step.schema == 1 {
                    PLUGIN_STEP_PROTOCOL_VERSION
                } else {
                    PLUGIN_INSTALLATION_PROTOCOL_VERSION
                }
            }
            Self::InvokePluginHost {
                operation: PluginHostOperation::ExportOtlp,
                ..
            } => OTLP_PLUGIN_PROTOCOL_VERSION,
            Self::InvokePluginHost {
                operation: PluginHostOperation::ExportTelemetry,
                ..
            } => TELEMETRY_PLUGIN_PROTOCOL_VERSION,
            // Renewal runs only through `RenewPortableCredential`'s admission;
            // the generic host route never carries it to any peer.
            Self::InvokePluginHost {
                operation: PluginHostOperation::RenewCredential,
                ..
            } => u16::MAX,
            // Translation runs only through `TranslatePortableBlocks`'
            // admission (private credential copy, translation slot).
            Self::InvokePluginHost {
                operation: PluginHostOperation::TranslateBlocks,
                ..
            } => u16::MAX,
            // Uninstall is destructive and its Controller saga relies on
            // exact-generation reactivation for compensation. Never let a
            // protocol-three Machine begin removal that it cannot undo.
            Self::InstallPlugin { .. } | Self::InvokePluginHost { .. } => {
                PLUGIN_HOST_EXECUTION_PROTOCOL_VERSION
            }
            Self::UninstallPlugin { .. } | Self::ReactivatePlugin { .. } => 5,
            Self::BeginLogin { .. }
            | Self::CancelLogin { .. }
            | Self::SubmitLoginCode { .. }
            | Self::FinalizeProviderAuthCandidate { .. } => 3,
            Self::Reconcile { .. }
            | Self::UpdateNpmComponent { .. }
            | Self::RefreshInventory { .. }
            | Self::AdapterRequest { .. }
            | Self::ProviderUsageAck { .. } => 1,
        }
    }

    /// MCP transport, memory, and Machine Browser relays.
    fn relay_protocol(&self) -> u16 {
        match self {
            Self::McpTransport {
                request:
                    crate::mcp_binding::TransportRequest::PrepareNative { .. }
                    | crate::mcp_binding::TransportRequest::ConfirmNative { .. },
                ..
            } => MCP_NATIVE_CONFIRMATION_PROTOCOL_VERSION,
            Self::McpTransport { .. } => MCP_TRANSPORT_PROTOCOL_VERSION,
            Self::MemoryRelay { identity, .. }
                if identity.surface_id.as_deref() == Some("direct_v2") =>
            {
                UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION
            }
            Self::MemoryRelay {
                identity, request, ..
            } if identity.surface_id.is_some() || request.path == "/mcp/direct" => {
                EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION
            }
            Self::MemoryRelay { .. } | Self::MemoryRelayReply { .. } => {
                MEMORY_RELAY_PROTOCOL_VERSION
            }
            Self::Browser {
                browser:
                    machine_browser::Command::Open {
                        policy_variant: Some(_),
                        ..
                    },
                ..
            } => machine_browser::POLICY_VARIANT_PROTOCOL,
            Self::Browser {
                browser:
                    machine_browser::Command::Open {
                        network: Some(_), ..
                    },
                ..
            } => MACHINE_BROWSER_NETWORK_PROTOCOL_VERSION,
            // The caller routes nothing else here.
            _ => MACHINE_BROWSER_PROTOCOL_VERSION,
        }
    }

    /// Named account commands: native logins, their usage and resets,
    /// account-sandbox controls and portable account usage and resets.
    fn named_account_protocol(&self) -> u16 {
        match self {
            Self::CollectNativeUsage { .. } => NATIVE_USAGE_PROTOCOL_VERSION,
            // Only a Machine that enforces the two-start spacing.
            Self::ConsumeNativeReset { .. } => NATIVE_RESET_SPACING_PROTOCOL_VERSION,
            Self::CollectPortableUsage { request, .. } if request.plugin_id == "antigravity" => {
                ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION
            }
            Self::RenewPortableCredential { request, .. } if request.plugin_id == "antigravity" => {
                ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION
            }
            Self::CollectPortableUsage { .. } => PORTABLE_USAGE_PROTOCOL_VERSION,
            Self::ConsumePortableReset { .. } => portable_usage::PORTABLE_RESET_PROTOCOL_VERSION,
            Self::RenewPortableCredential { .. } => {
                portable_usage::PORTABLE_RENEWAL_PROTOCOL_VERSION
            }
            Self::TranslatePortableBlocks { .. } => {
                portable_usage::PORTABLE_TRANSLATION_PROTOCOL_VERSION
            }
            Self::AccountSandboxFence { .. } | Self::AccountSandboxRemove { .. } => {
                ACCOUNT_FENCE_PROTOCOL_VERSION
            }
            Self::PrepareColocatedWorkspace { pending, .. }
                if pending.base_session_id.is_some() =>
            {
                COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION
            }
            Self::PrepareColocatedWorkspace { .. } => COLOCATED_WORKSPACE_PROTOCOL_VERSION,
            Self::PurgeNativeConversation { .. } => NATIVE_CONVERSATION_PURGE_PROTOCOL_VERSION,
            // Native login lifecycle (the caller routes nothing else here).
            _ => PROVIDER_ACCOUNT_PROTOCOL_VERSION,
        }
    }

    /// Minimum negotiated protocol required for an upgraded Machine to accept
    /// `self` from a Controller.
    ///
    /// Matches [`Self::minimum_protocol`] except for `MemoryRelay`: pre-62
    /// Controllers (protocols 60/61, before protocol 62 existed) emitted
    /// `MemoryRelay` carrying `surface_id` or `/mcp/direct` under the original
    /// `MEMORY_RELAY_PROTOCOL_VERSION` floor. Keeping the receive floor at
    /// `MEMORY_RELAY_PROTOCOL_VERSION` lets an upgraded protocol-62 Machine
    /// connect to an older Controller without closing the WebSocket, while the
    /// upgraded Controller still enforces `minimum_protocol() == 62` outbound
    /// toward pre-62 Machines.
    #[must_use]
    pub fn minimum_receive_protocol(&self) -> u16 {
        match self {
            Self::MemoryRelay { .. } | Self::MemoryRelayReply { .. } => {
                MEMORY_RELAY_PROTOCOL_VERSION
            }
            _ => self.minimum_protocol(),
        }
    }
}

/// Execution actions have their own floors inside the shared envelope.
fn execution_protocol(action: &execution::Action) -> u16 {
    match action {
        execution::Action::PrepareManagedRound { round } if !round.documents.is_empty() => {
            MANAGED_CONTEXT_PROTOCOL_VERSION
        }
        execution::Action::DeliverManagedArtifact { .. } => MANAGED_IMAGE_PROTOCOL_VERSION,
        execution::Action::PrepareManagedRound { round }
            if round.profile == cowboy_provider_sdk::ManagedRuntimeProfile::ImageV1 =>
        {
            MANAGED_IMAGE_PROTOCOL_VERSION
        }
        execution::Action::WorktreeCleanup { .. } => execution::WORKTREE_CLEANUP_PROTOCOL,
        execution::Action::Recover { .. } => EXECUTION_RECOVERY_PROTOCOL_VERSION,
        execution::Action::SelectEnvironment { selection, .. } if selection.sets_access() => {
            PROJECT_ACCESS_PROTOCOL_VERSION
        }
        execution::Action::SelectEnvironment { .. } => PROJECT_ENVIRONMENT_PROTOCOL_VERSION,
        execution::Action::PrepareManagedEnvironment { .. } => MANAGED_ENVIRONMENT_PROTOCOL_VERSION,
        execution::Action::InstallCallGateway { grant }
        | execution::Action::RevokeCallGateway { grant }
            if grant.mcp =>
        {
            MCP_TRANSPORT_PROTOCOL_VERSION
        }
        execution::Action::PreflightManagedRound { .. } => MANAGED_PREFLIGHT_PROTOCOL_VERSION,
        execution::Action::InspectRiskProfile { .. } => RISK_PROFILE_PROTOCOL_VERSION,
        _ if action.automation_execution() => AUTOMATION_EXECUTION_PROTOCOL_VERSION,
        _ if action.managed_call() => MANAGED_CALL_PROTOCOL_VERSION,
        _ => EXECUTION_ENVIRONMENT_PROTOCOL_VERSION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_selection_with_access_needs_the_newer_reader() {
        let floor = |fields: &str| {
            execution_protocol(&execution::Action::SelectEnvironment {
                session_id: "s".into(),
                workspace_id: "m".into(),
                selection: Box::new(serde_json::from_str(fields).unwrap()),
            })
        };
        assert_eq!(
            floor(r#"{"project":"m","profile":"heavy-build"}"#),
            PROJECT_ENVIRONMENT_PROTOCOL_VERSION
        );
        for fields in [
            r#"{"project":"m","profile":"host-admin"}"#,
            r#"{"project":"m","access":["cloudflare"]}"#,
            r#"{"project":"m","write":["/srv/m"]}"#,
        ] {
            assert_eq!(floor(fields), PROJECT_ACCESS_PROTOCOL_VERSION);
        }
    }

    #[test]
    fn advance_requires_the_direct_era_fence_protocol_while_query_and_abort_stay_at_73() {
        let agent = || session_agents::AgentRef {
            agent_no: 1,
            provider: "codex".into(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
        };
        let advance = MachineCommand::AdvanceSessionAgent {
            request_id: "request".into(),
            session_id: "session".into(),
            operation_id: "operation".into(),
            from: agent(),
            to: session_agents::AgentRef {
                agent_no: 2,
                ..agent()
            },
        };
        let query = MachineCommand::QuerySessionAgent {
            request_id: "request".into(),
            session_id: "session".into(),
        };
        let abort = MachineCommand::AbortSessionAgentAdvance {
            request_id: "request".into(),
            session_id: "session".into(),
            operation_id: "operation".into(),
        };
        assert_eq!(DIRECT_ERA_FENCE_PROTOCOL_VERSION, 74);
        assert_eq!(
            advance.minimum_protocol(),
            DIRECT_ERA_FENCE_PROTOCOL_VERSION
        );
        assert_eq!(
            advance.minimum_receive_protocol(),
            DIRECT_ERA_FENCE_PROTOCOL_VERSION
        );
        assert_eq!(SESSION_AGENTS_PROTOCOL_VERSION, 73);
        for command in [query, abort] {
            assert_eq!(command.minimum_protocol(), SESSION_AGENTS_PROTOCOL_VERSION);
            assert_eq!(
                command.minimum_receive_protocol(),
                SESSION_AGENTS_PROTOCOL_VERSION
            );
        }
        const { assert!(DIRECT_ERA_FENCE_PROTOCOL_VERSION <= MACHINE_PROTOCOL_VERSION) };
    }
}
