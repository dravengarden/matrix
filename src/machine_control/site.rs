//! Bind existing finite Plugin operations to this core Service and the actual
//! authenticated Machine route. No proposed graph, wire identity or historical
//! receipt can create a local Service owner. This is not authorization.
use super::{ConnectionToken, MachineCommand, MachineControl};

/// Borrowed claims only. Field names keep the two identity axes distinct;
/// validation compares them with the established owner and live route.
struct ClaimedSite<'a> {
    service: &'a str,
    machine: &'a str,
}

fn claimed_site(command: &MachineCommand) -> Option<ClaimedSite<'_>> {
    let (service, machine) = match command {
        MachineCommand::Projects {
            service_id,
            machine_id,
            ..
        } => (service_id, machine_id),
        MachineCommand::Execution { request, .. } => (&request.service_id, &request.machine_id),
        MachineCommand::CodeBufferNavigation { request, .. } => {
            (&request.service_id, &request.machine_id)
        }
        MachineCommand::CodeBufferSync { request, .. } => {
            (&request.service_id, &request.machine_id)
        }
        MachineCommand::ObservePluginInstallation { query, .. } => {
            (&query.service_id, &query.machine_id)
        }
        MachineCommand::InstallPluginStep { step, .. }
        | MachineCommand::QueryPluginInstallStep { step, .. } => {
            (&step.service_id, &step.machine_id)
        }
        MachineCommand::UninstallPluginStep { step, .. }
        | MachineCommand::QueryPluginUninstallStep { step, .. }
        | MachineCommand::QueryPluginUninstallRecovery { step, .. } => {
            (&step.service_id, &step.machine_id)
        }
        MachineCommand::QueryTelemetryBinding { step, .. }
        | MachineCommand::CommitTelemetryBinding { step, .. } => {
            (&step.service_id, &step.machine_id)
        }
        MachineCommand::RecoverTelemetryBinding { recovery, .. }
        | MachineCommand::QueryTelemetryRecovery { recovery, .. } => {
            (&recovery.step.service_id, &recovery.step.machine_id)
        }
        MachineCommand::QueryTelemetryRecoveryAudit { query, .. } => {
            (&query.step.service_id, &query.step.machine_id)
        }
        MachineCommand::ExportBoundTelemetry { attempt, .. } => {
            (&attempt.service_id, &attempt.machine_id)
        }
        // Existing unscoped wire commands still use their own authenticated
        // transport/domain checks. Never invent a Site by inspecting opaque
        // adapter payloads or encrypted Provider credentials. Exhaustive match:
        // adding a wire command requires an explicit core classification.
        MachineCommand::Reconcile { .. }
        | MachineCommand::QueryAccountAdmission { .. }
        | MachineCommand::StopAccountAdmission { .. }
        | MachineCommand::BeginLogin { .. }
        | MachineCommand::BeginNativeLogin { .. }
        | MachineCommand::QueryNativeProfile { .. }
        | MachineCommand::ExportNativeLogin { .. }
        | MachineCommand::CollectNativeUsage { .. }
        | MachineCommand::ConsumeNativeReset { .. }
        | MachineCommand::CollectPortableUsage { .. }
        | MachineCommand::ConsumePortableReset { .. }
        | MachineCommand::RenewPortableCredential { .. }
        | MachineCommand::TranslatePortableBlocks { .. }
        | MachineCommand::NativeLogout { .. }
        | MachineCommand::QueryLoginStop { .. }
        | MachineCommand::AdvanceSessionAgent { .. }
        | MachineCommand::QuerySessionAgent { .. }
        | MachineCommand::AbortSessionAgentAdvance { .. }
        | MachineCommand::AttestExistingColocated { .. }
        | MachineCommand::QueryWorkerExit { .. }
        | MachineCommand::AccountSandboxFence { .. }
        | MachineCommand::AccountSandboxRemove { .. }
        | MachineCommand::PrepareColocatedWorkspace { .. }
        | MachineCommand::PurgeNativeConversation { .. }
        | MachineCommand::BackgroundCommand { .. }
        | MachineCommand::Workflow { .. }
        | MachineCommand::PrepareNativeBinding { .. }
        | MachineCommand::CancelLogin { .. }
        | MachineCommand::CancelLoginRequest { .. }
        | MachineCommand::SubmitLoginCode { .. }
        | MachineCommand::UpdateNpmComponent { .. }
        | MachineCommand::RefreshInventory { .. }
        | MachineCommand::InstallPlugin { .. }
        | MachineCommand::UninstallPlugin { .. }
        | MachineCommand::ReactivatePlugin { .. }
        | MachineCommand::ApplyProviderAuth { .. }
        | MachineCommand::FinalizeProviderAuthCandidate { .. }
        | MachineCommand::AdapterRequest { .. }
        | MachineCommand::InvokePluginHost { .. }
        | MachineCommand::ProviderUsageAck { .. }
        // A reply completes an existing waiter on this connection only.
        | MachineCommand::ManagedCallReply { .. }
        | MachineCommand::MemoryRelayReply { .. }
        // The Controller selects the home Machine from its own configuration.
        | MachineCommand::MemoryRelay { .. }
        | MachineCommand::McpTransport { .. }
        // Browser routes check owner, account and instance before dispatch.
        | MachineCommand::Browser { .. } => return None,
    };
    Some(ClaimedSite { service, machine })
}

impl MachineControl {
    pub(super) fn matches_site(
        &self,
        connection: &ConnectionToken,
        service: &str,
        machine: &str,
    ) -> bool {
        self.service.as_str() == service && connection.0.machine_id == machine
    }

    /// Finite resolution captures this owner's original authenticated route.
    /// Reopening a Service retains its durable name, not its old connections.
    pub fn scoped_operation_connection(
        &self,
        service: &str,
        machine: &str,
    ) -> Result<ConnectionToken, String> {
        if self.service.as_str() != service {
            return Err("Machine operation Service owner mismatch".into());
        }
        self.operation_connection(machine)
    }

    // Called inside BOTH outgoing channel locks, before registering a waiter
    // or sending bytes. Generic command/send entrypoints cannot bypass this.
    pub(super) fn check_command_site(
        &self,
        connection: &ConnectionToken,
        command: &MachineCommand,
    ) -> Result<(), String> {
        if claimed_site(command)
            .is_some_and(|site| !self.matches_site(connection, site.service, site.machine))
        {
            return Err("Machine operation Site mismatch".into());
        }
        Ok(())
    }
}

impl MachineControl {
    #[allow(clippy::too_many_arguments)]
    pub fn install_with_account_admission(
        &self,
        machine_id: String,
        epoch: String,
        colocated: bool,
        protocol: u16,
        tx: super::mpsc::UnboundedSender<MachineCommand>,
        account_admission: crate::machine_protocol::account_admission::Capabilities,
    ) -> ConnectionToken {
        self.install_negotiated(
            machine_id,
            epoch,
            colocated,
            protocol,
            tx,
            account_admission,
            (false, false),
        )
    }

    /// Publish the authenticated capabilities with the connection. A resume
    /// racing registration must not see a temporary capability downgrade.
    #[allow(clippy::too_many_arguments)]
    pub fn install_negotiated(
        &self,
        machine_id: String,
        epoch: String,
        colocated: bool,
        protocol: u16,
        tx: super::mpsc::UnboundedSender<MachineCommand>,
        account_admission: crate::machine_protocol::account_admission::Capabilities,
        (hibernation_epoch, managed_resume): (bool, bool),
    ) -> ConnectionToken {
        let mut live = self.live.write();
        let token = ConnectionToken::new(machine_id.clone(), epoch);
        live.disconnect(&machine_id);
        live.connections.insert(
            machine_id,
            super::Connection {
                token: token.clone(),
                colocated,
                protocol,
                account_admission,
                hibernation_epoch,
                managed_resume,
                local_mcp: false,
                background_commands: None,
                gateway_installs: std::sync::Arc::default(),
                bg_control_lane: std::sync::Arc::new(tokio::sync::Semaphore::new(
                    super::background_command::BG_CONTROL_LANE_PERMITS,
                )),
                bg_wait_lane: std::sync::Arc::new(tokio::sync::Semaphore::new(
                    super::background_command::BG_WAIT_LANE_PERMITS,
                )),
                workflows: None,
                wf_control_lane: std::sync::Arc::new(tokio::sync::Semaphore::new(
                    super::workflow::WF_CONTROL_LANE_PERMITS,
                )),
                tx,
                connected_at: std::time::Instant::now(),
            },
        );
        token
    }

    /// Read both capabilities from the same authenticated connection. Absence
    /// defers a managed resume, while an explicit lack of support denies it.
    #[must_use]
    pub fn connection_protocol_and_resume(&self, machine: &str) -> Option<(u16, bool)> {
        self.live
            .read()
            .connections
            .get(machine)
            .map(|connection| (connection.protocol, connection.managed_resume))
    }

    /// Admission evidence is scoped to the exact authenticated connection.
    pub fn account_admission_capabilities(
        &self,
        token: &ConnectionToken,
    ) -> Option<crate::machine_protocol::account_admission::Capabilities> {
        self.live
            .read()
            .connections
            .get(token.machine_id())
            .filter(|connection| connection.token.same(token))
            .map(|connection| connection.account_admission.clone())
    }

    pub fn check_account_admission(
        &self,
        machine: &str,
        provider: &str,
        account: &crate::provider_account::ProviderAccountId,
    ) -> Result<(), &'static str> {
        // The ordinary availability checks still own disconnected routes.
        self.live
            .read()
            .connections
            .get(machine)
            .map_or(Ok(()), |connection| {
                connection
                    .account_admission
                    .check(connection.protocol, provider, account)
            })
    }

    pub fn account_is_serialized(
        &self,
        machine: &str,
        provider: &str,
        account: &crate::provider_account::ProviderAccountId,
    ) -> bool {
        self.live
            .read()
            .connections
            .get(machine)
            .is_some_and(|connection| connection.account_admission.serialized(provider, account))
    }
}

impl MachineControl {
    pub(super) fn check_protocol(
        connection: &super::Connection,
        command: &MachineCommand,
    ) -> Result<(), String> {
        if let Some(account) = command.credential_account() {
            connection.account_admission.check(
                connection.protocol,
                &account.provider,
                &account.account_id,
            )?;
        }
        if let MachineCommand::CollectPortableUsage { request, .. } = command {
            for sidecar in &request.sidecars {
                connection.account_admission.check(
                    connection.protocol,
                    &sidecar.plugin_id,
                    &request.account_id,
                )?;
            }
        }
        let required = command.minimum_protocol();
        if connection.protocol < required {
            if matches!(
                command,
                MachineCommand::QueryAccountAdmission { .. }
                    | MachineCommand::StopAccountAdmission { .. }
            ) {
                return Err("capability_unavailable".into());
            }
            return Err(format!(
                "Machine negotiated protocol {}, but this command requires {required}",
                connection.protocol
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod account_admission_tests {
    use super::*;
    use crate::machine_protocol::{
        SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION as VERSION,
        account_admission::{Capabilities, SerializedAccount},
    };

    #[test]
    fn account_admission_latch_denies_old_or_missing_advertisement_before_transport() {
        let control = MachineControl::default();
        let account = SerializedAccount::new(
            "fixture",
            &crate::provider_account::ProviderAccountId::default(),
        );
        let login = |provider: &str| MachineCommand::BeginLogin {
            request_id: "login".into(),
            provider: provider.into(),
            account_id: account.account_id.clone(),
            auth_method: None,
        };
        for (version, reported) in [(VERSION - 1, vec![]), (VERSION, vec![])] {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            control.install_with_account_admission(
                "m".into(),
                version.to_string(),
                false,
                version,
                tx,
                Capabilities::new(vec![account.clone()], reported),
            );
            assert_eq!(
                control.send("m", login("fixture")).unwrap_err(),
                "broker_capability_missing"
            );
            assert!(rx.try_recv().is_err());
            control.send("m", login("other")).unwrap();
            assert!(matches!(
                rx.try_recv(),
                Ok(MachineCommand::BeginLogin { .. })
            ));
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        control.install_with_account_admission(
            "m".into(),
            "capable".into(),
            false,
            VERSION,
            tx,
            Capabilities::new(vec![account.clone()], vec![account.clone()]),
        );
        control.send("m", login("fixture")).unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(MachineCommand::BeginLogin { .. })
        ));
    }
}
