//! Which commands to a Machine use an account. Those have rules of their own
//! about it, and the Machine takes them one at a time for each account
//! ([`MachineCommand::credential_account`]). So each has to name it.
use super::MachineCommand as C;
use crate::machine_protocol::PluginHostOperation as O;

/// Every command, without a default: a new one has to be put here.
const fn uses_account(command: &C) -> bool {
    match command {
        C::BeginLogin { .. }
        | C::BeginNativeLogin { .. }
        | C::ExportNativeLogin { .. }
        | C::CollectNativeUsage { .. }
        | C::ConsumeNativeReset { .. }
        | C::CollectPortableUsage { .. }
        | C::ConsumePortableReset { .. }
        | C::RenewPortableCredential { .. }
        | C::TranslatePortableBlocks { .. }
        | C::NativeLogout { .. }
        | C::ApplyProviderAuth { .. }
        | C::PrepareNativeBinding { .. } => true,
        // The last two run only as part of a command that names the account.
        C::InvokePluginHost { operation, .. } => match operation {
            O::CollectUsage | O::ResetUsage => true,
            O::DecorateActivity
            | O::ExportTelemetry
            | O::ExportOtlp
            | O::RenewCredential
            | O::TranslateBlocks => false,
        },
        // Stops and questions about an account, and all that has none.
        C::AdvanceSessionAgent { .. }
        | C::QuerySessionAgent { .. }
        | C::AbortSessionAgentAdvance { .. }
        | C::AttestExistingColocated { .. }
        | C::QueryAccountAdmission { .. }
        | C::StopAccountAdmission { .. }
        | C::Execution { .. }
        | C::Reconcile { .. }
        | C::QueryNativeProfile { .. }
        | C::QueryLoginStop { .. }
        | C::QueryWorkerExit { .. }
        | C::AccountSandboxFence { .. }
        | C::AccountSandboxRemove { .. }
        | C::PurgeNativeConversation { .. }
        | C::PrepareColocatedWorkspace { .. }
        | C::BackgroundCommand { .. }
        | C::Workflow { .. }
        | C::CancelLogin { .. }
        | C::CancelLoginRequest { .. }
        | C::SubmitLoginCode { .. }
        | C::UpdateNpmComponent { .. }
        | C::RefreshInventory { .. }
        | C::InstallPlugin { .. }
        | C::ObservePluginInstallation { .. }
        | C::InstallPluginStep { .. }
        | C::QueryPluginInstallStep { .. }
        | C::UninstallPlugin { .. }
        | C::UninstallPluginStep { .. }
        | C::QueryPluginUninstallStep { .. }
        | C::QueryPluginUninstallRecovery { .. }
        | C::QueryTelemetryBinding { .. }
        | C::CommitTelemetryBinding { .. }
        | C::RecoverTelemetryBinding { .. }
        | C::QueryTelemetryRecovery { .. }
        | C::QueryTelemetryRecoveryAudit { .. }
        | C::ExportBoundTelemetry { .. }
        | C::ReactivatePlugin { .. }
        | C::FinalizeProviderAuthCandidate { .. }
        | C::AdapterRequest { .. }
        | C::Projects { .. }
        | C::CodeBufferSync { .. }
        | C::CodeBufferNavigation { .. }
        | C::ProviderUsageAck { .. }
        | C::ManagedCallReply { .. }
        | C::MemoryRelay { .. }
        | C::McpTransport { .. }
        | C::MemoryRelayReply { .. }
        | C::Browser { .. } => false,
    }
}

/// Refuses a command that uses an account and does not say which.
pub(super) fn check(command: &C) -> Result<(), String> {
    if uses_account(command) && command.credential_account().is_none() {
        return Err("Machine command does not name its account".to_owned());
    }
    Ok(())
}
