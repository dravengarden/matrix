//! Protocol 81 subset copied from Matrix 68e580ad7ad79c634f211474a3e522253b27a265.

use serde::{Deserialize, Serialize};

pub mod browser;
mod codec;
mod connection;
pub mod execution;
pub mod extensions;
mod memory;
pub use memory::*;
mod plugin;
pub mod removal;
mod runtime;
pub mod translation;
mod usage;
pub use codec::*;
pub use connection::*;
pub use plugin::*;
pub use runtime::*;
pub use usage::ProviderUsageEvent;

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
    TranslatePortableBlocks {
        request_id: String,
        request: Box<translation::PortableTranslationRequest>,
    },
    Browser {
        request_id: String,
        browser: browser::Command,
    },
    MemoryRelay {
        request_id: String,
        identity: MemoryIdentity,
        request: MemoryRequest,
    },
    MemoryRelayReply {
        request_id: String,
        response: MemoryResponse,
    },
    ManagedCallReply {
        request_id: String,
        response: serde_json::Value,
    },
    AdapterRequest {
        request_id: String,
        adapter: WorkspaceAdapter,
        payload: AdapterPayload,
    },
    AttestExistingColocated {
        request_id: String,
        pending: Box<execution::ColocatedPendingV1>,
        expected_cwd: String,
        allow_in_place: bool,
    },
    UninstallPluginStep {
        request_id: String,
        step: Box<removal::UninstallStep>,
    },
    InstallPluginStep {
        request_id: String,
        step: Box<InstallStep>,
        plugin: Box<DesiredPlugin>,
    },
    QueryPluginUninstallStep {
        request_id: String,
        step: Box<removal::UninstallStep>,
    },
    QueryPluginInstallStep {
        request_id: String,
        step: Box<InstallStep>,
    },
    ObservePluginInstallation {
        request_id: String,
        query: Box<InstallTargetQuery>,
    },
    NativeLogout {
        request_id: String,
        logout: NativeLogoutRequest,
    },
    BeginNativeLogin {
        request_id: String,
        provider: String,
        account_id: ProviderAccountId,
        spec: NativeLoginSpec,
    },
    QueryNativeProfile {
        request_id: String,
        provider: String,
        account_id: ProviderAccountId,
        generation: u64,
        login_request_id: String,
    },
    CollectPortableUsage {
        request_id: String,
        request: Box<PortableUsageRequest>,
    },
    /// Spends one reset that a person confirmed. Never sent twice.
    ConsumePortableReset {
        request_id: String,
        request: Box<PortableResetRequest>,
    },
    /// The signed usage reader of one verified login. It reads, never spends.
    CollectNativeUsage {
        request_id: String,
        profile: Box<NativeProfileReceipt>,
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
    Browser {
        browser: browser::Event,
    },
    MemoryRelayRequest {
        request_id: String,
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_no: Option<u32>,
        request: MemoryRequest,
    },
    MemoryRelayResponse {
        request_id: String,
        response: MemoryResponse,
    },
    ManagedCall {
        request_id: String,
        grant: Grant,
        // The door rejects unsupported actions with a correlated answer.
        action: serde_json::Value,
    },
    AdapterResponse {
        request_id: String,
        accepted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refusal: Option<serde_json::Value>,
    },
    NativeLogoutObserved {
        request_id: String,
        observation: Option<NativeLogoutObservation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<AccountBusy>,
    },
    NativeProfileCompleted {
        profile: NativeProfileReceipt,
    },
    NativeProfileObserved {
        request_id: String,
        profile: Option<Box<NativeProfileReceipt>>,
    },
    Inventory {
        components: Vec<ComponentInventory>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspaces: Option<Vec<MachineWorkspace>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_identities: Option<Vec<WorkspaceRootIdentity>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_revision: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_owner: Option<Owner>,
        observed_at_ms: i64,
    },
    ProviderUsageBatch {
        producer_id: String,
        first_sequence: u64,
        last_sequence: u64,
        events: Vec<ProviderUsageEvent>,
    },
    HostResources {
        resources: HostResources,
        observed_at_ms: i64,
    },
    // Unsolicited after Welcome, even when the capability is unavailable.
    BackgroundCommandCapability {
        capability: BackgroundCapability,
        observed_at_ms: i64,
    },
    PluginUninstallStep {
        request_id: String,
        observation: Box<removal::StepObservation>,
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
    PluginHostResponse {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<AccountBusy>,
        request_id: String,
        accepted: bool,
        // Without the field the plugin may have started.
        #[serde(default = "started_unless_proven")]
        started: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<serde_json::Value>,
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
    /// An unused event with its exact enclosing text for private retention.
    #[serde(skip)]
    Unknown {
        kind: String,
        raw: String,
    },
    // Only a tag that serde does not recognize reaches the second pass.
    // Invalid fields on a recognized tag must still fail.
    #[doc(hidden)]
    #[serde(other, skip_serializing)]
    Unrecognized,
}

const fn started_unless_proven() -> bool {
    true
}

// A frame can contain a login code, credential bundle, or private text.
impl std::fmt::Debug for MachineFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MachineFrame(..)")
    }
}

// Protocol 81 AdapterRequest subset for session-owned Git worktrees and for
// file names inside one of them.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceAdapter {
    #[serde(rename = "workspace-extension")]
    Extension,
    Workspace,
    Code,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AdapterPayload {
    Workspace(WorkspaceRequest),
    Retire(RetireCheckout),
    Files(FileSearch),
    View(CheckoutView),
    Program(ProgramRequest),
}

/// A read program of one session, in the sandbox of the Machine.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgramRequest {
    Program { session: String, step: ProgramStep },
}

/// The service starts a run and answers the operations its program asks for.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProgramStep {
    Start {
        source: String,
        typescript: bool,
        timeout_ms: u64,
        sdk: String,
    },
    Poll {
        run: String,
    },
    Reply {
        run: String,
        call: u64,
        reply: serde_json::Value,
    },
    Cancel {
        run: String,
    },
}

/// No prepare fields. An older workspace adapter must refuse this.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetireCheckout {
    pub retire: String,
    pub project: String,
    pub checkout: String,
    pub proof: String,
}

/// Only a declared id can be started. A renewal cannot create a run.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckAction {
    List,
    Start {
        check: String,
        operation: String,
        epoch: String,
    },
    Renew {
        operation: String,
        ticket: String,
    },
}

/// Operations on a prepared checkout. Only a check start runs project code.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckoutView {
    Checks {
        root: String,
        session: String,
        action: CheckAction,
    },
    Tree {
        root: String,
        path: String,
    },
    File {
        root: String,
        path: String,
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
    /// Against the start of the session with `base`, else its last commit.
    Changes {
        root: String,
        base: bool,
    },
    Selection {
        root: String,
        source: String,
        path: String,
        base: Option<String>,
    },
    FileBlob {
        root: String,
        path: String,
    },
    Log {
        root: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        worktrees: Vec<String>,
    },
    Commit {
        root: String,
        oid: String,
    },
    Patch {
        root: String,
        oid: String,
        path: String,
    },
    Diff {
        root: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old: Option<String>,
        base: bool,
        context: u64,
        whitespace: bool,
    },
    #[serde(untagged)]
    Extension(Box<extensions::Request>),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSearch {
    pub root: String,
    #[serde(rename = "type")]
    pub operation: SearchOperation,
    pub query: String,
    pub limit: u32,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchOperation {
    Search,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    pub root: String,
    pub session_id: String,
    pub base_session_id: Option<String>,
    /// `false` leaves out what the base has not committed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_uncommitted: Option<bool>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub grant_id: String,
    pub parent_session_id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_api: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_actions: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mcp: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeLogoutRequest {
    pub account_id: ProviderAccountId,
    pub provider_id: String,
    pub generation: u64,
    pub login_request_id: String,
    pub operation_id: String,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeLogoutObservation {
    pub request: NativeLogoutRequest,
    pub succeeded: Option<bool>,
    pub profile_cleaned: bool,
    pub process_trees_exited: bool,
    pub credential_cleared: Option<bool>,
    pub history_retained: Option<bool>,
}

/// The Machine starts nothing of it after `expires_at_ms`, and refuses it with
/// any other package or credential than these.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableResetRequest {
    pub account_id: ProviderAccountId,
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    pub auth_generation: u64,
    pub reset: ResetRequest,
    pub expires_at_ms: i64,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetRequest {
    pub provider: String,
    pub idempotency_key: String,
    /// The grant that the person confirmed, and no other.
    pub expected_credit_id: String,
}

/// Portable Google usage never asks for sidecars (empty by default on the Machine).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableUsageRequest {
    pub account_id: ProviderAccountId,
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
    pub auth_generation: u64,
    pub payload: serde_json::Value,
}
