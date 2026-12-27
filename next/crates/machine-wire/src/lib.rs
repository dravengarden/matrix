//! Protocol 81 subset copied from Matrix 68e580ad7ad79c634f211474a3e522253b27a265.

use serde::{Deserialize, Serialize};

mod codec;
mod connection;
mod plugin;
mod runtime;
pub use codec::*;
pub use connection::*;
pub use plugin::*;
pub use runtime::*;

pub const MACHINE_PROTOCOL_VERSION: u16 = 81;
pub const RUNTIME_PROTOCOL_VERSION: u16 = 13;
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)]
pub enum MachineFrame {
    Challenge {
        challenge_id: String,
        nonce: String,
        expires_at_ms: i64,
        proof_version: u16,
    },
    Hello {
        hello: MachineHello,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device_report: Option<DeviceReport>,
    },
    Welcome {
        protocol: u16,
        controller_epoch: u64,
        heartbeat_interval_ms: u64,
        desired_components: [(); 0],
    },
    Reject {
        reason: String,
    },
    Command {
        command: MachineCommand,
    },
    Event {
        event: MachineEvent,
    },
    Runtime {
        frame: Frame,
    },
    Heartbeat {
        sent_at_ms: i64,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)]
pub enum MachineCommand {
    InstallPluginStep {
        request_id: String,
        step: Box<InstallStep>,
        plugin: Box<DesiredPlugin>,
    },
    QueryPluginInstallStep {
        request_id: String,
        step: Box<InstallStep>,
    },
    ObservePluginInstallation {
        request_id: String,
        query: Box<InstallTargetQuery>,
    },
    BeginLogin {
        request_id: String,
        provider: String,
        #[serde(default, skip_serializing_if = "ProviderAccountId::is_default")]
        account_id: ProviderAccountId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth_method: Option<String>,
    },
    SubmitLoginCode {
        request_id: String,
        code: String,
    },
    CancelLoginRequest {
        request_id: String,
        login_request_id: String,
    },
    ApplyProviderAuth {
        request_id: String,
        envelope: Box<SealedProviderAuth>,
    },
    FinalizeProviderAuthCandidate {
        request_id: String,
        provider_id: String,
        #[serde(default, skip_serializing_if = "ProviderAccountId::is_default")]
        account_id: ProviderAccountId,
        auth_method: String,
        candidate_request_id: String,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)]
pub enum MachineEvent {
    HostResources {
        resources: HostResources,
        observed_at_ms: i64,
    },
    // Unsolicited after Welcome, even when the capability is unavailable.
    BackgroundCommandCapability {
        capability: BackgroundCapability,
        observed_at_ms: i64,
    },
    PluginInstallationStep {
        request_id: String,
        observation: Box<InstallObservation>,
    },
    PluginInstallationTarget {
        request_id: String,
        observation: Box<InstallTargetObservation>,
    },
    PluginInventory {
        plugins: Vec<PluginInventory>,
        observed_at_ms: i64,
    },
    CommandResult {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<AccountBusy>,
        request_id: String,
        accepted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    LoginChallenge {
        request_id: String,
        provider: String,
        verification_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_code: Option<String>,
        input_required: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_label: Option<String>,
        secret_input: bool,
        expires_at_ms: i64,
    },
    LoginState {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<AccountBusy>,
        request_id: String,
        provider: String,
        state: AuthState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    ServiceAuthCandidate {
        request_id: String,
        provider_id: String,
        #[serde(default, skip_serializing_if = "ProviderAccountId::is_default")]
        account_id: ProviderAccountId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native_identity: Option<NativeIdentity>,
        auth_method: String,
        provider_version: String,
        generation_digest: String,
        auth_contract_fingerprint: String,
        portable_schema: String,
        bundle: std::collections::BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_label: Option<String>,
    },
    ProviderAuthRefreshCandidate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native_identity: Option<NativeIdentity>,
        request_id: String,
        provider_id: String,
        #[serde(default, skip_serializing_if = "ProviderAccountId::is_default")]
        account_id: ProviderAccountId,
        expected_generation: u64,
        provider_version: String,
        generation_digest: String,
        auth_contract_fingerprint: String,
        portable_schema: String,
        auth_method: String,
        bundle: std::collections::BTreeMap<String, String>,
    },
    ProviderAuthReceipt {
        request_id: String,
        provider_id: String,
        #[serde(default, skip_serializing_if = "ProviderAccountId::is_default")]
        account_id: ProviderAccountId,
        auth_generation: u64,
        replica_state: ProviderReplicaState,
        materialization_state: ProviderMaterializationState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

// A frame can contain a login code, credential bundle, or private text.
impl std::fmt::Debug for MachineFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MachineFrame(..)")
    }
}
