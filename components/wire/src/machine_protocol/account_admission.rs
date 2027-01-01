//! Account-scoped admission observations. No credential or filesystem authority
//! is carried by a holder view; stop addresses the exact operation ID.

use crate::provider_account::ProviderAccountId;
pub use crate::runtime_wire::account_admission::{AccountBusy, HolderKind};
use serde::{Deserialize, Serialize};

pub const ACCOUNT_BUSY: &str = "account_busy";
pub const CAPABILITY_MISSING: &str = "broker_capability_missing";
pub const CONTAINMENT_UNAVAILABLE: &str = "containment_unavailable";

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SerializedAccount {
    pub provider: String,
    pub account_id: ProviderAccountId,
}

impl SerializedAccount {
    pub fn new(provider: &str, account_id: &ProviderAccountId) -> Self {
        Self {
            provider: provider.to_owned(),
            account_id: account_id.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdmissionState {
    Reserved,
    Spawned,
    Stopping,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    #[serde(flatten)]
    pub busy: AccountBusy,
    pub fence: u64,
    pub state: AdmissionState,
    #[serde(default)]
    pub replacing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_id: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// Durable requirements and the exact authenticated connection's advertisement.
/// A missing or downgraded advertisement cannot erase a requirement.
#[derive(Debug, Clone, Default)]
pub struct Capabilities {
    required: std::collections::BTreeSet<SerializedAccount>,
    reported: std::collections::BTreeSet<SerializedAccount>,
}

impl Capabilities {
    pub fn new(required: Vec<SerializedAccount>, reported: Vec<SerializedAccount>) -> Self {
        Self {
            required: required.into_iter().collect(),
            reported: reported.into_iter().collect(),
        }
    }

    pub fn check(
        &self,
        protocol: u16,
        provider: &str,
        account: &ProviderAccountId,
    ) -> Result<(), &'static str> {
        let scope = SerializedAccount::new(provider, account);
        if self.required.contains(&scope)
            && (protocol < super::SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION
                || !self.reported.contains(&scope))
        {
            return Err(CAPABILITY_MISSING);
        }
        Ok(())
    }

    pub fn serialized(&self, provider: &str, account: &ProviderAccountId) -> bool {
        self.reported
            .contains(&SerializedAccount::new(provider, account))
    }
}

impl super::MachineCommand {
    /// Scope of commands that can operate on credentials. Used at the final
    /// connection dispatch fence, including legacy/default host collectors.
    pub fn credential_account(&self) -> Option<SerializedAccount> {
        use super::{MachineCommand as C, PluginHostOperation as O};
        match self {
            C::BeginLogin {
                provider,
                account_id,
                ..
            }
            | C::BeginNativeLogin {
                provider,
                account_id,
                ..
            } => Some(SerializedAccount::new(provider, account_id)),
            C::ExportNativeLogin { request, .. } => Some(SerializedAccount::new(
                &request.profile.provider_id,
                &request.profile.account_id,
            )),
            C::CollectNativeUsage { profile, .. } | C::ConsumeNativeReset { profile, .. } => Some(
                SerializedAccount::new(&profile.provider_id, &profile.account_id),
            ),
            C::CollectPortableUsage { request, .. } => Some(SerializedAccount::new(
                &request.plugin_id,
                &request.account_id,
            )),
            C::ConsumePortableReset { request, .. } => Some(SerializedAccount::new(
                &request.plugin_id,
                &request.account_id,
            )),
            C::IdleRenewal { account_id, .. } => Some(SerializedAccount::new("codex", account_id)),
            C::RenewPortableCredential { request, .. } => Some(SerializedAccount::new(
                &request.plugin_id,
                &request.account_id,
            )),
            C::TranslatePortableBlocks { request, .. } => Some(SerializedAccount::new(
                &request.plugin_id,
                &request.account_id,
            )),
            C::NativeLogout { logout, .. } => Some(SerializedAccount::new(
                &logout.provider_id,
                &logout.account_id,
            )),
            C::ApplyProviderAuth { envelope, .. } => Some(SerializedAccount::new(
                &envelope.provider_id,
                &envelope.account_id,
            )),
            C::PrepareNativeBinding { binding, .. } => Some(SerializedAccount::new(
                &binding.target.provider_id,
                &binding.target.account_id,
            )),
            C::InvokePluginHost {
                plugin_id,
                operation: O::CollectUsage | O::ResetUsage,
                ..
            } => Some(SerializedAccount::new(
                plugin_id,
                &ProviderAccountId::default(),
            )),
            _ => None,
        }
    }
}

use super::{
    ComponentInventory, ConnectionMode, MachineCapacity, MachineWorkspace, Platform,
    PluginInventory, WorkspaceRootIdentity, background_command, machine_browser, projects,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineHello {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub serialized_accounts: Vec<SerializedAccount>,
    pub machine_id: String,
    pub display_name: String,
    pub platform: Platform,
    pub arch: String,
    pub connection_mode: ConnectionMode,
    pub min_protocol: u16,
    pub max_protocol: u16,
    pub min_runtime_protocol: u16,
    pub max_runtime_protocol: u16,
    pub host_build: String,
    /// Fresh value signed by the enrolled machine credential at the transport
    /// handshake. Local UDS connections leave both fields absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_signature: Option<String>,
    /// X25519 public key used only to seal Service-scoped Provider credential
    /// replicas to this Machine. It is enrolled and challenge-bound separately
    /// from the Ed25519 signing identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption_public_key: Option<String>,
    #[serde(default)]
    pub components: Vec<ComponentInventory>,
    /// Product-level Plugin installations. Internal components remain a
    /// developer diagnostic and never define ordinary scheduling.
    #[serde(default, alias = "providers")]
    pub plugins: Vec<PluginInventory>,
    /// Signed capability inventory used by the Controller to select only
    /// Agent Plugin bindings this exact Machine can decode and activate. An absent
    /// inventory is a legacy Machine and fails closed for install/upgrade.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::convergence::deserialize_provider_contracts"
    )]
    pub provider_contracts: Option<cowboy_provider_sdk::ProviderContractInventory>,
    /// Generic outer Plugin/package/release/host decoder capabilities. This
    /// is distinct from the narrower Agent Provider payload contract above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_contracts: Option<cowboy_plugin_sdk::PluginContractInventory>,
    /// Explicit launch roots exported by the Machine. Cowboy never sends an
    /// arbitrary controller-side path to a remote host.
    #[serde(default)]
    pub workspaces: Vec<MachineWorkspace>,
    /// Machine-owned identity of the object behind each advertised root.
    #[serde(default)]
    pub workspace_identities: Vec<WorkspaceRootIdentity>,
    /// Revision of the owner that produced `workspaces` (host or Cowboy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_owner: Option<projects::Owner>,
    /// Scheduling envelope declared by the stable host. Active usage is
    /// controller-derived so a reconnect cannot under-report existing
    /// session leases.
    #[serde(default)]
    pub capacity: MachineCapacity,
    /// Whether this Machine can run owner-operated browsers and with which
    /// installed Plugin generation. Absent on Machines without the Plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<machine_browser::Capability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_commands: Option<background_command::Capability>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_protocol::{
        MachineCommand, MachineEvent, SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION as VERSION,
    };

    #[test]
    fn account_admission_commands_and_busy_reply_are_gated_and_additive() {
        let account = ProviderAccountId::default();
        for command in [
            MachineCommand::QueryAccountAdmission {
                request_id: "q".into(),
                provider: "fixture".into(),
                account_id: account.clone(),
            },
            MachineCommand::StopAccountAdmission {
                request_id: "s".into(),
                provider: "fixture".into(),
                account_id: account.clone(),
                operation_id: "op".into(),
            },
        ] {
            assert_eq!(command.minimum_protocol(), VERSION);
            assert_eq!(
                serde_json::from_value::<MachineCommand>(serde_json::to_value(&command).unwrap())
                    .unwrap(),
                command
            );
        }
        let old: MachineEvent = serde_json::from_value(serde_json::json!({
            "event":"plugin_host_response", "request_id":"r", "accepted":true, "started":true
        }))
        .unwrap();
        assert!(matches!(
            old,
            MachineEvent::PluginHostResponse { busy: None, .. }
        ));
        let busy = AccountBusy {
            provider: "fixture".into(),
            account_id: account,
            holder_kind: HolderKind::Worker,
            operation_id: "op".into(),
        };
        let reply = MachineEvent::PluginHostResponse {
            request_id: "r".into(),
            accepted: false,
            started: false,
            payload: None,
            detail: Some(ACCOUNT_BUSY.into()),
            busy: Some(busy.clone()),
        };
        let encoded = serde_json::to_value(&reply).unwrap();
        assert_eq!(encoded["busy"]["holder_kind"], "worker");
        assert_eq!(
            serde_json::from_value::<MachineEvent>(encoded).unwrap(),
            reply
        );
        assert!(crate::machine_protocol::reset_refusal_unsent(
            Some(false),
            ACCOUNT_BUSY
        ));
        assert!(!crate::machine_protocol::reset_refusal_unsent(
            Some(true),
            ACCOUNT_BUSY
        ));
        assert_eq!(
            crate::machine_protocol::native_usage_error_code(ACCOUNT_BUSY),
            ACCOUNT_BUSY
        );
    }
}
