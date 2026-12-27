//! Protocol 81 subset copied from Matrix 68e580ad7ad79c634f211474a3e522253b27a265.

use crate::{PluginContractInventory, PluginInventory, ProviderContractInventory};
use serde::{Deserialize, Serialize};
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge_signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption_public_key: Option<String>,
    pub components: Vec<ComponentInventory>,
    pub plugins: Vec<PluginInventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_contracts: Option<ProviderContractInventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_contracts: Option<PluginContractInventory>,
    pub workspaces: Vec<MachineWorkspace>,
    pub workspace_identities: Vec<WorkspaceRootIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_owner: Option<Owner>,
    pub capacity: MachineCapacity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<BrowserCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_commands: Option<BackgroundCapability>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct SerializedAccount {
    pub provider: String,
    pub account_id: ProviderAccountId,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Platform {
    Linux,
    Macos,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ConnectionMode {
    LocalUds,
    OutboundTls,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ComponentKind {
    MachineHost,
    AcpRuntime,
    ProviderAdapter,
    ProviderCli,
    CodeAdapter,
    ZedAdapter,
    ZedServer,
    ManagedNode,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ComponentState {
    Missing,
    Downloading,
    Staged,
    Active,
    Draining,
    RollingBack,
    Failed,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ComponentId {
    pub kind: ComponentKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub slot: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ComponentInventory {
    pub id: ComponentId,
    pub state: ComponentState,
    pub version: String,
    pub generation: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_generation: Option<String>,
    pub active_leases: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<ComponentUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ComponentUpdate {
    pub latest_version: String,
    pub available: bool,
    pub source: String,
    pub checked_at_ms: i64,
    pub installable: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AuthState {
    Unsupported,
    SignedOut,
    Pending,
    SignedIn,
    Expired,
    Error,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct MachineCapacity {
    pub max_sessions: u32,
    pub draining: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct MachineWorkspace {
    pub id: String,
    pub display_name: String,
    pub canonical_path: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceRootIdentity {
    pub workspace_id: String,
    pub incarnation: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealedProviderAuth {
    pub envelope_schema: u16,
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "ProviderAccountId::is_default")]
    pub account_id: ProviderAccountId,
    pub auth_generation: u64,
    pub auth_contract_fingerprint: String,
    pub projection_schema: String,
    pub action: ProviderAuthAction,
    pub ephemeral_public_key: String,
    pub nonce: String,
    pub ciphertext: String,
    pub service_public_key: String,
    pub signature: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderAuthAction {
    Apply,
    Wipe,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Owner {
    Host,
    Cowboy,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct BackgroundCapability {
    pub ready: bool,
    pub max_concurrent: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct BrowserCapability {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_ipv4_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guarded_policy: Option<bool>,
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    pub max_instances: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<BrowserNetwork>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Reason {
    NotAvailable,
    HostRequirements,
    SandboxUnavailable,
    ConfinementUnverified,
    ListenerDetected,
    StorageExceeded,
    ProfileNewerThanRuntime,
    Superseded,
    LoginEnded,
    LoginMismatch,
    Deadline,
    Grace,
    Reclaim,
    Revoked,
    Disabled,
    OwnerRequest,
    Capacity,
    Memory,
    Busy,
    Failed,
    Unknown,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct NativeIdentity {
    pub authority: String,
    pub subject: String,
    pub tenant: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProviderAccountId(String);
impl Default for ProviderAccountId {
    fn default() -> Self {
        Self("default".into())
    }
}

impl ProviderAccountId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_default(&self) -> bool {
        self.0 == "default"
    }
}

impl TryFrom<String> for ProviderAccountId {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value == "default"
            || (value.len() == 36
                && value.bytes().enumerate().all(|(index, byte)| {
                    if [8, 13, 18, 23].contains(&index) {
                        byte == b'-'
                    } else {
                        byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
                    }
                }))
        {
            Ok(Self(value))
        } else {
            Err("invalid Provider account identity")
        }
    }
}

impl From<ProviderAccountId> for String {
    fn from(value: ProviderAccountId) -> Self {
        value.0
    }
}

impl std::str::FromStr for ProviderAccountId {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_from(value.to_owned())
    }
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineEnrollRequest {
    pub token: String,
    pub public_key: String,
    pub encryption_public_key: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct MachineEnrollResponse {
    pub service_id: String,
    pub machine_id: String,
    pub display_name: String,
    pub fingerprint: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum BrowserNetwork {
    Ipv4OnlyV1,
}

/// Attached to the resident Hello by machine_cli/handshake_frames.rs.
/// Only the authenticated connection may interpret this separate observation.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceReport {
    pub body: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostResources {
    pub memory_total_bytes: u64,
    pub memory_available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_free_bytes: u64,
    pub load_1m_milli: u64,
    pub cpu_count: u32,
    pub disk_total_bytes: u64,
    pub disk_available_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_memory_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_headroom_bytes: Option<u64>,
    pub uptime_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_low_watermark_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<BrowserResources>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserResources {
    pub running: u32,
    pub max_instances: u32,
    pub memory_bytes: u64,
    pub budget_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occupied_slots: Option<u32>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeProfileReceipt {
    pub account_id: ProviderAccountId,
    pub provider_id: String,
    pub request_id: String,
    pub generation: u64,
    pub method: String,
    pub provider_version: String,
    pub generation_digest: String,
    pub auth_contract_fingerprint: String,
    pub identity: NativeIdentity,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeLoginSpec {
    pub generation: u64,
    pub method: String,
    pub provider_version: String,
    pub generation_digest: String,
}
