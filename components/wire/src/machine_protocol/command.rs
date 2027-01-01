//! Controller-to-Machine command contract.
use super::{
    ComponentId, Deserialize, DesiredComponent, DesiredPlugin, NativeResetRequest,
    PluginHostOperation, SealedProviderAuth, Serialize, background_command, code_buffer_navigation,
    code_buffer_sync, execution, machine_browser, memory_relay, native_promotion, native_usage,
    plugin_install, plugin_step, portable_usage, projects, session_agents, telemetry_binding,
    telemetry_export, telemetry_recovery, telemetry_recovery_audit, workflow,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum MachineCommand {
    AdvanceSessionAgent {
        request_id: String,
        session_id: String,
        operation_id: String,
        from: session_agents::AgentRef,
        to: session_agents::AgentRef,
    },
    QuerySessionAgent {
        request_id: String,
        session_id: String,
    },
    AbortSessionAgentAdvance {
        request_id: String,
        session_id: String,
        operation_id: String,
    },
    AttestExistingColocated {
        request_id: String,
        pending: crate::execution_environment::ColocatedPendingV1,
        expected_cwd: String,
        allow_in_place: bool,
    },
    QueryAccountAdmission {
        request_id: String,
        provider: String,
        account_id: crate::provider_account::ProviderAccountId,
    },
    StopAccountAdmission {
        request_id: String,
        provider: String,
        account_id: crate::provider_account::ProviderAccountId,
        operation_id: String,
    },
    Execution {
        request_id: String,
        request: Box<execution::Request>,
    },
    Reconcile {
        request_id: String,
        components: Vec<DesiredComponent>,
    },
    BeginNativeLogin {
        request_id: String,
        provider: String,
        account_id: crate::provider_account::ProviderAccountId,
        spec: crate::provider_account::NativeLoginSpec,
    },
    QueryNativeProfile {
        request_id: String,
        provider: String,
        account_id: crate::provider_account::ProviderAccountId,
        generation: u64,
        login_request_id: String,
    },
    /// Read a retained named login into an authenticated, correlated reply.
    ExportNativeLogin {
        request_id: String,
        request: Box<native_promotion::Request>,
    },
    CollectNativeUsage {
        request_id: String,
        profile: Box<crate::provider_account::NativeProfileReceipt>,
    },
    /// Spend one banked usage reset of a verified named native login through
    /// its signed collector; answered by `PluginHostResponse`, whose `started`
    /// says whether the collector may have reached the Provider.
    ConsumeNativeReset {
        request_id: String,
        profile: Box<crate::provider_account::NativeProfileReceipt>,
        request: NativeResetRequest,
        dispatch: native_usage::NativeResetDispatch,
    },
    /// Answered only by `PluginHostResponse`; see [`portable_usage`].
    CollectPortableUsage {
        request_id: String,
        request: Box<portable_usage::PortableUsageRequest>,
    },
    /// Answered only by `PluginHostResponse`; see
    /// [`portable_usage::PortableResetRequest`].
    ConsumePortableReset {
        request_id: String,
        request: Box<portable_usage::PortableResetRequest>,
    },
    /// Answered only by `PluginHostResponse`; see
    /// [`portable_usage::PortableRenewalRequest`].
    RenewPortableCredential {
        request_id: String,
        request: Box<portable_usage::PortableRenewalRequest>,
    },
    /// Answered only by `PluginHostResponse`; see
    /// [`portable_usage::PortableTranslationRequest`].
    TranslatePortableBlocks {
        request_id: String,
        request: Box<portable_usage::PortableTranslationRequest>,
    },
    NativeLogout {
        request_id: String,
        logout: crate::provider_account::NativeLogoutRequest,
    },
    QueryLoginStop {
        request_id: String,
        login: crate::provider_account::LoginStopRequest,
    },
    QueryWorkerExit {
        request_id: String,
        worker: crate::provider_account::WorkerExitRequest,
    },
    /// Fence or admit one account in this Machine's account-sandbox daemon;
    /// answered only by `AccountSandboxFenceObserved`.
    AccountSandboxFence {
        request_id: String,
        fence: crate::provider_account::AccountFenceRequest,
    },
    /// Remove a revoked account's home and system user in this Machine's
    /// account-sandbox daemon; answered only by `AccountSandboxRemoveObserved`.
    AccountSandboxRemove {
        request_id: String,
        remove: crate::provider_account::AccountRemoveRequest,
    },
    /// Purge one deleted session's native conversation artifacts after
    /// confirming writer exit and holding the per-account start fence;
    /// answered only by `NativeConversationPurged`.
    PurgeNativeConversation {
        request_id: String,
        purge: crate::provider_account::NativeConversationPurgeRequest,
    },
    PrepareColocatedWorkspace {
        request_id: String,
        pending: crate::execution_environment::ColocatedPendingV1,
    },
    /// Controller-owned Target Machine background command RPC (Machine 57+).
    BackgroundCommand {
        request_id: String,
        request: Box<background_command::Command>,
    },
    /// Controller-owned Target Machine workflow RPC (Machine 60+).
    Workflow {
        request_id: String,
        request: Box<workflow::Command>,
    },
    PrepareNativeBinding {
        request_id: String,
        binding: Box<crate::provider_account::PreparedBinding>,
    },
    BeginLogin {
        request_id: String,
        provider: String,
        #[serde(
            default,
            skip_serializing_if = "crate::provider_account::ProviderAccountId::is_default"
        )]
        account_id: crate::provider_account::ProviderAccountId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth_method: Option<String>,
    },
    CancelLogin {
        request_id: String,
    },
    /// Separately correlated acceptance, never process-exit evidence.
    CancelLoginRequest {
        request_id: String,
        login_request_id: String,
    },
    SubmitLoginCode {
        request_id: String,
        code: String,
    },
    UpdateNpmComponent {
        request_id: String,
        component: ComponentId,
    },
    RefreshInventory {
        request_id: String,
    },
    InstallPlugin {
        request_id: String,
        plugin: Box<DesiredPlugin>,
    },
    ObservePluginInstallation {
        request_id: String,
        query: Box<plugin_install::InstallTargetQuery>,
    },
    InstallPluginStep {
        request_id: String,
        step: Box<plugin_install::InstallStep>,
        plugin: Box<DesiredPlugin>,
    },
    QueryPluginInstallStep {
        request_id: String,
        step: Box<plugin_install::InstallStep>,
    },
    UninstallPlugin {
        request_id: String,
        plugin_id: String,
        generation_digest: String,
    },
    /// An immutable, Machine-journaled step. The RPC correlation ID is not
    /// the durable operation identity. Duplicate steps never re-execute.
    UninstallPluginStep {
        request_id: String,
        step: Box<plugin_step::UninstallStep>,
    },
    /// Read only: a missing receipt never authorizes resending the effect.
    QueryPluginUninstallStep {
        request_id: String,
        step: Box<plugin_step::UninstallStep>,
    },
    /// A coherent local snapshot of historical receipt and current slot.
    /// Read only; never authorizes replay, restoration or fence removal.
    QueryPluginUninstallRecovery {
        request_id: String,
        step: Box<plugin_step::UninstallStep>,
    },
    QueryTelemetryBinding {
        request_id: String,
        step: Box<telemetry_binding::BindingStep>,
    },
    CommitTelemetryBinding {
        request_id: String,
        step: Box<telemetry_binding::BindingStep>,
    },
    RecoverTelemetryBinding {
        request_id: String,
        recovery: Box<telemetry_recovery::RecoveryRequest>,
    },
    QueryTelemetryRecovery {
        request_id: String,
        recovery: Box<telemetry_recovery::RecoveryRequest>,
    },
    QueryTelemetryRecoveryAudit {
        request_id: String,
        query: Box<telemetry_recovery_audit::RecoveryAuditQuery>,
    },
    ExportBoundTelemetry {
        request_id: String,
        attempt: Box<telemetry_export::ExportAttempt>,
    },
    /// Compensate a Controller uninstall saga whose durable session commit
    /// failed after the Machine removed its active link. Only retained,
    /// previously verified generation bytes may be re-activated.
    ReactivatePlugin {
        request_id: String,
        plugin_id: String,
        generation_digest: String,
    },
    IdleRenewal {
        request_id: String,
        account_id: crate::provider_account::ProviderAccountId,
        generation: u64,
        operation: String,
        phase: String,
        expires_ms: u64,
    },
    ApplyProviderAuth {
        request_id: String,
        envelope: Box<SealedProviderAuth>,
    },
    FinalizeProviderAuthCandidate {
        request_id: String,
        provider_id: String,
        #[serde(
            default,
            skip_serializing_if = "crate::provider_account::ProviderAccountId::is_default"
        )]
        account_id: crate::provider_account::ProviderAccountId,
        auth_method: String,
        candidate_request_id: String,
    },
    /// Forward one stable Cowboy product request to a versioned adapter on
    /// the Machine. Raw Zed protobuf never crosses this boundary.
    AdapterRequest {
        request_id: String,
        adapter: String,
        payload: serde_json::Value,
        /// The exact Machine-minted incarnation this request's Workspace
        /// observation was resolved against. The Machine re-resolves its own
        /// root and refuses before reading when that object no longer matches.
        /// The Controller never mints, derives or defaults this value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_incarnation: Option<String>,
    },
    /// Closed core project registry operations; never forwarded to a Plugin.
    Projects {
        request_id: String,
        service_id: String,
        machine_id: String,
        request: projects::Request,
    },
    CodeBufferSync {
        request_id: String,
        request: Box<code_buffer_sync::Request>,
    },
    CodeBufferNavigation {
        request_id: String,
        request: Box<code_buffer_navigation::Request>,
    },
    /// Execute one signed host operation against the active exact Plugin and
    /// authentication generation on this Machine.
    InvokePluginHost {
        request_id: String,
        plugin_id: String,
        plugin_version: String,
        generation_digest: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auth_generation: Option<u64>,
        operation: PluginHostOperation,
        payload: serde_json::Value,
    },
    ProviderUsageAck {
        producer_id: String,
        sequence: u64,
    },
    /// The Controller's single reply to a Machine-forwarded managed call.
    ManagedCallReply {
        request_id: String,
        response: serde_json::Value,
    },
    /// Ask this home Machine to serve one relayed memory request.
    MemoryRelay {
        request_id: String,
        identity: memory_relay::Identity,
        request: memory_relay::Request,
    },
    /// Controller-authorized operations on connection-local MCP handles.
    McpTransport {
        request_id: String,
        request: crate::mcp_binding::TransportRequest,
    },
    /// The Controller's single reply to a Machine-relayed memory request.
    MemoryRelayReply {
        request_id: String,
        response: memory_relay::Response,
    },
    /// One Machine browser lifecycle command; the display itself never
    /// travels here (`machine_browser::STREAM_PATH`).
    Browser {
        request_id: String,
        browser: machine_browser::Command,
    },
}
