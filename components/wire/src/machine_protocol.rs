//! Stable control contract between Cowboy and a `cowboy-machine` host.
//!
//! ACP worker traffic remains defined by [`crate::runtime_wire`]. Zed's raw
//! protocol remains isolated in the GPL adapter. This module owns only machine
//! identity, inventory, component lifecycle, and multiplexing.

#![warn(clippy::pedantic)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use serde::{Deserialize, Serialize};

pub mod account_scope;
pub mod background_command;
pub mod code_buffer_navigation;
pub mod code_buffer_sync;
pub mod code_observer;
pub mod execution;
pub mod installation_revision;
pub mod machine_browser;
pub mod memory_relay;
pub mod plugin_install;
pub mod plugin_recovery;
pub mod plugin_step;
pub mod projects;
pub mod session_code;
pub mod telemetry_binding;
pub mod telemetry_export;
pub mod telemetry_recovery;
pub mod telemetry_recovery_audit;
pub mod workflow;

mod challenge_proof;
mod convergence;
pub use challenge_proof::{challenge_proof_v1, challenge_proof_v2, challenge_proof_v3};
pub use convergence::{ComponentConvergence, ComponentConvergenceState, PluginLifecycleOwner};

/// An owner-confirmed or owner-scheduled reset of a named native account's
/// banked usage limit (`ConsumeNativeReset`), sent only by that account's
/// signed collector inside its verified native home.
pub const NATIVE_RESET_PROTOCOL_VERSION: u16 = 49;
pub const FORK_WORKSPACE_MODE_PROTOCOL_VERSION: u16 = 54;
/// Machines speaking Machine 55+ with negotiated Runtime 10+ accept epoch-bound
/// `CoreCommand::DrainCrashedWorker`, route `WorkerCommand::DrainCrashed` to
/// Runtime 10+ workers, require worker `Frame::CrashedDrainCompleted` plus
/// sandbox unit confirmation, and emit broker-only `Frame::CrashedWorkerDrained`.
pub const CRASHED_WORKER_DRAIN_PROTOCOL_VERSION: u16 = 55;
/// Machines speaking Machine 56+ accept Controller-authoritative
/// `MachineCommand::PurgeNativeConversation` and perform confined,
/// writer-quiesced removal of deleted native conversation artifacts.
pub const NATIVE_CONVERSATION_PURGE_PROTOCOL_VERSION: u16 = 56;
/// Machines speaking Machine 57+ accept Controller-owned standalone
/// `MachineCommand::BackgroundCommand` RPCs and emit
/// `MachineEvent::BackgroundCommandResponse`, `BackgroundCommandTerminal`, and
/// `BackgroundCommandCapability` (`docs/antigravity-d3-background-commands.md`).
pub const BACKGROUND_COMMANDS_PROTOCOL_VERSION: u16 = 57;
/// Machines speaking Machine 58+ accept `StartSession::subagent_policy`, verify
/// the selected worker binary supports `--subagent-policy`, and pass the trusted
/// Tier B subagent policy down into the worker and execution descriptor
/// (`docs/antigravity-m3-complete-subagents.md` §5.2).
pub const SUBAGENT_LAUNCH_POLICY_PROTOCOL_VERSION: u16 = 58;
/// Machines speaking Machine 59+ accept `StartSession::swarm_policy`, verify
/// the selected worker binary supports `--swarm-policy`, and pass the trusted
/// Stage 3 Swarm worker launch policy down into the worker and execution
/// descriptor (`docs/antigravity-stage3-swarm-design.md` §5).
pub const SWARM_LAUNCH_POLICY_PROTOCOL_VERSION: u16 = 59;
/// Machines speaking Machine 60+ handle Cowboy Automation run staging,
/// preflight, stop fencing, `CoW` checkpoints, and reconciliation
/// (`docs/automations.md` §2, §5).
pub const AUTOMATION_EXECUTION_PROTOCOL_VERSION: u16 = 60;
/// Machines speaking Machine 61+ accept Controller-owned Target-hosted
/// `MachineCommand::Workflow` RPCs, emit `WorkflowResponse`/`WorkflowRpc`/
/// `WorkflowTerminal`/`WorkflowCapability`, and accept
/// `StartSession::workflow_agent_policy` verified against `--workflow-agent-policy`
/// (`docs/antigravity-stage4-run-workflow-design.md`).
pub const WORKFLOWS_PROTOCOL_VERSION: u16 = 61;
pub use crate::experiment_wire::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION;
pub const MANAGED_PREFLIGHT_PROTOCOL_VERSION: u16 = 64;
pub const BACKGROUND_COMMAND_PROGRESS_PROTOCOL_VERSION: u16 = 65;
pub const COLOCATED_WORKSPACE_PROTOCOL_VERSION: u16 = 66;
pub const SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION: u16 = 67;
/// Antigravity named account vaults and the read-only promotion of an
/// existing native sign-in. Older peers must not receive these credentials.
pub const ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION: u16 = 68;
/// Machines speaking Machine 69+ accept `StartSession::provider_credential_auth_generation`
/// to supply a newer Controller-admitted same-account native login generation's
/// credential directory to an older session home while keeping its `HOME` and
/// conversation history intact.
pub const NATIVE_CREDENTIAL_DONOR_PROTOCOL_VERSION: u16 = 69;
/// Protocol 69 also carries optional source-worktree intent for colocated sessions.
pub const COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION: u16 = 69;
/// Protocol 70 adds the opt-in non-Git in-place colocated workspace mode.
pub const COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION: u16 = 70;
/// Protocol 71 unifies the Matrix MCP surface.
pub const UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION: u16 = 71;
pub const RISK_PROFILE_PROTOCOL_VERSION: u16 = 72;
pub const SESSION_AGENTS_PROTOCOL_VERSION: u16 = 73;
/// Protocol 74 Machines prove Direct worker absence across predecessor eras
/// before an agent advance (req-dx7e2a). Only they may receive an advance.
pub const DIRECT_ERA_FENCE_PROTOCOL_VERSION: u16 = 74;
/// Protocol 75 Machines translate document blocks with a named portable
/// account's signed collector (`TranslatePortableBlocks`), in the account's
/// vault replica scope on a private credential copy (req-9d4t6e).
pub use portable_usage::PORTABLE_TRANSLATION_PROTOCOL_VERSION;
/// Per-unit browser capabilities and observed confinement after Welcome.
pub const BROWSER_PER_UNIT_PROTOCOL_VERSION: u16 = 78;
/// Protocol 79 enforces Device custody and reports account-scoped local removal.
pub const PINNED_CUSTODY_PROTOCOL_VERSION: u16 = 79;
/// Protocol 80 Machines accept a project's environment selection before its
/// keeper is prepared or replaced (`SelectEnvironment`).
pub const PROJECT_ENVIRONMENT_PROTOCOL_VERSION: u16 = 80;
/// Protocol 81 Machines read a selection's `host-admin`, `access` and `write`.
/// Whether they isolate sessions is their own setting.
pub const PROJECT_ACCESS_PROTOCOL_VERSION: u16 = 81;
pub const MACHINE_PROTOCOL_VERSION: u16 = PROJECT_ACCESS_PROTOCOL_VERSION;
pub mod account_admission;
pub mod colocated;
mod command;
pub use crate::session_agent_advance as session_agents;
pub use command::MachineCommand;
pub mod native_promotion;
pub use crate::wrap_up::WRAP_UP_STEERING_PROTOCOL_VERSION;
/// The conservative reading of a `PluginHostResponse` that omits `started`.
const fn started_unless_proven() -> bool {
    true
}
/// Named portable accounts' usage (`CollectPortableUsage`): the signed
/// collector runs in the account's vault replica scope, never the Service's.
pub const PORTABLE_USAGE_PROTOCOL_VERSION: u16 = 50;
/// Controller-owned account-sandbox controls: fences (`AccountSandboxFence`,
/// the kill switch and suspension stop an account's units through the
/// Machine's daemon) and the revocation's removal of an account's home and
/// user (`AccountSandboxRemove`). Both arrived in the same unreleased
/// protocol 48, so no Machine speaks 48 without them.
pub const ACCOUNT_FENCE_PROTOCOL_VERSION: u16 = 48;
/// Named subscription accounts (other than native-only Providers) keep their
/// credentials in the account's Service vault: Machines sign in at account
/// scope with a native identity recipe and apply, refresh and launch from
/// account-scope replicas of subscription Providers.
pub const PORTABLE_SUBSCRIPTION_PROTOCOL_VERSION: u16 = 47;
/// Managed rounds accept a context ask's exported history documents
/// (`ChildRound::documents`) as their whole workspace.
pub const MANAGED_CONTEXT_PROTOCOL_VERSION: u16 = 46;
/// Connection-scoped signed MCP process commands and responses.
pub const MCP_TRANSPORT_PROTOCOL_VERSION: u16 = 43;
/// Expiring native descriptor receipts require explicit ownership confirmation.
pub const MCP_NATIVE_CONFIRMATION_PROTOCOL_VERSION: u16 = 44;
/// Machine browser instances (`machine_browser::Command`/`Event`) and the
/// dedicated display stream they attach to.
pub const MACHINE_BROWSER_PROTOCOL_VERSION: u16 = 45;
/// A browser `Open` carrying the account Provider's network policy
/// (`BrowserNetwork`, R3-15). Older Machines deny the unknown field and
/// would drop the connection, so the Controller never sends it below this.
pub const MACHINE_BROWSER_NETWORK_PROTOCOL_VERSION: u16 = 48;
/// Sessions relay memory through the Machine that owns the backend.
pub const MEMORY_RELAY_PROTOCOL_VERSION: u16 = 41;
/// Machines route `CoreCommand::CancelSubagent` to a worker that reports
/// `supports_subagent_cancel`, and refuse it for any other worker.
pub const SUBAGENT_CANCEL_PROTOCOL_VERSION: u16 = 40;
/// Workers create a session's first thread with ACP `session/fork`
/// (`StartSession::native_fork`), and workspace preparation can start an
/// isolated worktree from another session's worktree state.
pub const NATIVE_FORK_PROTOCOL_VERSION: u16 = 39;
/// Machines move an existing named session's worker binding to a release its
/// login carries over to (identical signed authentication), keeping the
/// native session and login generation.
pub const NAMED_RELEASE_CARRY_PROTOCOL_VERSION: u16 = 38;
/// Read-only quota collection in a verified named native profile.
pub const NATIVE_USAGE_PROTOCOL_VERSION: u16 = 37;
mod host_resources;
pub use host_resources::{BrowserResources, HostResources, ObservedHostResources};
mod native_usage;
mod portable_bundle;
pub use portable_bundle::PortableCredentialBundle;
pub mod portable_usage;
pub use native_usage::{
    NATIVE_RESET_OUTCOMES, NATIVE_RESET_SPACING_PROTOCOL_VERSION, NativeResetDispatch,
    NativeResetRequest, PRE_START_RESET_REFUSALS, native_usage_error_code,
    project_native_reset_reply, reset_refusal_unsent,
};

pub const CURRENT_TURN_PROTOCOL_VERSION: u16 = 34;
pub const DELIVERY_CONTROLS_PROTOCOL_VERSION: u16 = 35;
/// Native image profiles, minimal input snapshots and verified deliveries.
pub const MANAGED_IMAGE_PROTOCOL_VERSION: u16 = 33;
/// `AgentInvoke` carries Controller-discovered operation names, not a frozen
/// transport allowlist. The envelope and authority checks remain unchanged.
pub const AGENT_CONTROL_PROTOCOL_VERSION: u16 = 32;
pub const EXECUTION_RECOVERY_PROTOCOL_VERSION: u16 = 27;
/// Machines host parent-scoped managed-call gateways and managed child rounds.
pub const MANAGED_CALL_PROTOCOL_VERSION: u16 = 28;
/// Machines start a read-only environment for a managed child whose Agent
/// runtime is another Machine's.
pub const MANAGED_ENVIRONMENT_PROTOCOL_VERSION: u16 = 29;
/// Machines accept `Grant::agent_api` and forward Agent API gateway actions.
pub const AGENT_API_PROTOCOL_VERSION: u16 = 30;
/// Explicit scoped actions and operation receipts, without executing writable code.
pub const AGENT_ACTION_PROTOCOL_VERSION: u16 = 31;
/// Account-bound authentication, native login/logout receipts and migration.
/// Product login/create rollout gates remain independent from wire support.
pub const PROVIDER_ACCOUNT_PROTOCOL_VERSION: u16 = 36;
/// Machines report host memory, swap, load and disk, and accept a
/// non-destructive session hibernation that stops only the live worker.
pub const HOST_RESOURCES_PROTOCOL_VERSION: u16 = 26;
pub const SESSION_HIBERNATION_PROTOCOL_VERSION: u16 = 26;
pub const PROJECT_REGISTRY_PROTOCOL_VERSION: u16 = 24;
pub const EXECUTION_ENVIRONMENT_PROTOCOL_VERSION: u16 = 23;
pub const MIN_MACHINE_PROTOCOL_VERSION: u16 = 1;
pub const PLUGIN_HOST_EXECUTION_PROTOCOL_VERSION: u16 = 7;
pub const TELEMETRY_PLUGIN_PROTOCOL_VERSION: u16 = 8;
pub const OTLP_PLUGIN_PROTOCOL_VERSION: u16 = 9;
pub const PLUGIN_STEP_PROTOCOL_VERSION: u16 = 10;
pub const PLUGIN_INSTALLATION_PROTOCOL_VERSION: u16 = 11;
pub const PLUGIN_RECOVERY_OBSERVATION_PROTOCOL_VERSION: u16 = 12;
/// Journaled effects have connection-bound, process-monotonic execution leases.
/// Retained request/receipt codecs and query protocol floors remain unchanged.
pub const PLUGIN_EXECUTION_LEASE_PROTOCOL_VERSION: u16 = 13;
/// Read-only durable telemetry binding evidence; no new effect admission.
pub const TELEMETRY_BINDING_OBSERVATION_PROTOCOL_VERSION: u16 = 14;
/// Namespace-CAS finite binding commands. This is not writer admission.
pub const TELEMETRY_BINDING_COMMIT_PROTOCOL_VERSION: u16 = 15;
/// A separately authorized single managed OTLP attempt; no writer enablement.
pub const TELEMETRY_BOUND_EXPORT_PROTOCOL_VERSION: u16 = 16;
/// Independently authorized closure of a reopened Prepared binding, not replay.
pub const TELEMETRY_BINDING_RECOVERY_PROTOCOL_VERSION: u16 = 17;
/// Read-only audit discovery by the complete original binding step.
pub const TELEMETRY_RECOVERY_AUDIT_PROTOCOL_VERSION: u16 = 18;
/// Closed installation target CAS, durable attempts and original-connection
/// leases. Negotiation is not independent Machine writer admission.
pub const PLUGIN_INSTALL_ATTEMPT_PROTOCOL_VERSION: u16 = 19;
/// Original-generation buffer synchronization through a separate core command.
/// Negotiation alone grants no effect and does not enable a Review consumer.
pub const CODE_BUFFER_SYNC_PROTOCOL_VERSION: u16 = 20;
/// Separate original-generation navigation acquisition, never generic forwarding.
pub const CODE_BUFFER_NAVIGATION_PROTOCOL_VERSION: u16 = 21;
/// The Machine mints and enforces a continuous identity for every advertised
/// workspace root. Negotiation carries an opaque observation, never a grant,
/// a filesystem proof the Controller can derive, or read authority.
pub const CODE_WORKSPACE_ROOT_IDENTITY_PROTOCOL_VERSION: u16 = 22;
/// Upper bound for the Machine's exponential retry delay when reconnecting to
/// the Controller. Controller startup reconciliation must cover this delay
/// before deciding that a detached worker did not survive a deployment.
pub const CONTROLLER_RECONNECT_MAX_BACKOFF_SECONDS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Linux,
    Macos,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionMode {
    LocalUds,
    OutboundTls,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentState {
    Missing,
    Downloading,
    Staged,
    Active,
    Draining,
    RollingBack,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthState {
    Unsupported,
    SignedOut,
    Pending,
    SignedIn,
    Expired,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ComponentId {
    pub kind: ComponentKind,
    /// Provider id or Zed compatibility key (normally the exact client/server
    /// version). Empty only for
    /// singleton components such as the Machine host and managed Node runtime.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub slot: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentInventory {
    pub id: ComponentId,
    pub state: ComponentState,
    pub version: String,
    pub generation: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_generation: Option<String>,
    #[serde(default)]
    pub active_leases: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Latest release observed from the component's authoritative update
    /// channel. Absent means the Machine could not establish a trustworthy
    /// comparison; it must not be interpreted as "up to date".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<ComponentUpdate>,
    /// An installed Plugin already supplies this slot from its own pinned
    /// generation, so the legacy host binary is not what sessions run. Set by
    /// the Controller projection; a Machine never reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentUpdate {
    pub latest_version: String,
    pub available: bool,
    pub source: String,
    pub checked_at_ms: i64,
    /// True only when Cowboy has a signed artifact it can reconcile. Release
    /// discovery alone never grants the browser authority to mutate a host.
    #[serde(default)]
    pub installable: bool,
}

pub use account_admission::MachineHello;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineCapabilities {
    /// Accepts non-destructive session hibernation.
    #[serde(default)]
    pub hibernation: bool,
    /// Starts sessions with a native `session/fork` and forked worktrees.
    #[serde(default)]
    pub native_fork: bool,
    /// Supports v54 committed-HEAD vs uncommitted-copy workspace fork modes.
    #[serde(default)]
    pub fork_workspace_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineCapacity {
    #[serde(default = "default_max_sessions")]
    pub max_sessions: u32,
    #[serde(default)]
    pub draining: bool,
}

impl Default for MachineCapacity {
    fn default() -> Self {
        Self {
            max_sessions: default_max_sessions(),
            draining: false,
        }
    }
}

fn default_max_sessions() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineWorkspace {
    pub id: String,
    pub display_name: String,
    pub canonical_path: String,
}

/// One Machine-minted observation of the object behind an advertised root.
/// `incarnation` is opaque: the Controller stores and echoes it, and cannot
/// derive, renew or compare it by any path, device, inode or revision value.
/// It stays out of `MachineWorkspace` so it never reaches the product machine
/// projection or the durable inventory document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRootIdentity {
    pub workspace_id: String,
    pub incarnation: String,
}

/// Bounds for one advertised incarnation. Longer or structurally ambiguous
/// values are refused rather than truncated into a colliding identity.
pub const MAX_WORKSPACE_INCARNATION_BYTES: usize = 128;

/// Closed set of Machine-owned adapter refusals that the Controller is allowed
/// to act on. This reports an observation the Machine already made; it is not
/// an instruction, an effect, a retry hint or a recovery signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterRefusal {
    /// The advertised root no longer holds the object that minted the carried
    /// incarnation. Nothing was read, so nothing needs to be reversed.
    WorkspaceRootIdentityChanged,
    /// The workspace Machine's bounded post-edit concurrency slots were
    /// saturated before any Code runtime or buffer open was dispatched (R5-M1).
    PostEditCapacity,
}

impl WorkspaceRootIdentity {
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        !self.workspace_id.is_empty()
            && self.workspace_id.len() <= 256
            && !self.incarnation.is_empty()
            && self.incarnation.len() <= MAX_WORKSPACE_INCARNATION_BYTES
            && self
                .incarnation
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    }
}

/// Controller-derived Machine health. Clients render this projection instead
/// of inferring runtime responsiveness from their local process table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineHealthState {
    Ready,
    Starting,
    Reconnecting,
    Updating,
    Degraded,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineHealthReason {
    RuntimeConnected,
    RuntimeStarting,
    RuntimeUnavailable,
    TransportReconnecting,
    TransportUnavailable,
    MachineUpdating,
    MachineReportedDegraded,
    MachineOffline,
    UnknownMachineStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineHealth {
    pub state: MachineHealthState,
    pub reason: MachineHealthReason,
    /// Controller time at which this projection was calculated.
    pub observed_at_ms: i64,
    /// Most recent authenticated Machine frame persisted by the Controller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at_ms: Option<i64>,
}

/// Browser-facing projection of one enrolled Machine. The HTTP registry route
/// and the product WebSocket share this exact type so periodic browser polling
/// cannot drift from the pushed control-plane state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineSummary {
    pub id: String,
    pub display_name: String,
    pub platform: String,
    pub architecture: String,
    pub status: String,
    pub local: bool,
    pub connected: bool,
    /// Connected AI runtime with free session capacity. Project ownership and
    /// Provider compatibility are checked separately by session placement.
    pub schedulable: bool,
    pub health: MachineHealth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub workspaces: Vec<MachineWorkspace>,
    /// Registered IDs concealed by default in the browser's project pickers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picker_hidden_workspaces: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_owner: Option<projects::Owner>,
    #[serde(default)]
    pub components: Vec<ComponentInventory>,
    #[serde(default)]
    pub plugins: Vec<PluginInventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_contracts: Option<cowboy_provider_sdk::ProviderContractInventory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_contracts: Option<cowboy_plugin_sdk::PluginContractInventory>,
    #[serde(default)]
    pub capacity: MachineCapacity,
    #[serde(default)]
    pub active_sessions: u32,
    /// Latest host observation from a Machine that reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ObservedHostResources>,
    /// Optional features the connected Machine negotiated.
    #[serde(default)]
    pub capabilities: MachineCapabilities,
    #[serde(default)]
    pub pending_updates: Vec<ComponentId>,
    /// Why an automatic component has not converged yet. Absent entries are
    /// converged; this list never authorizes an install by itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub convergence: Vec<ComponentConvergence>,
    /// Who owns this Machine's Plugin membership. A managed Machine takes it
    /// from a Service-side document; its clients offer no lifecycle action.
    #[serde(default)]
    pub plugin_lifecycle: PluginLifecycleOwner,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginInstallationState {
    Missing,
    Installing,
    Active,
    Uninstalling,
    Incompatible,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderReplicaState {
    Absent,
    Pending,
    Storing,
    Current,
    Failed,
    Revoking,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMaterializationState {
    NotInstalled,
    Applying,
    Current,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInventory {
    #[serde(alias = "provider_id")]
    pub plugin_id: String,
    #[serde(alias = "provider_version")]
    pub plugin_version: String,
    #[serde(default = "default_agent_plugin_kind")]
    pub plugin_kind: cowboy_plugin_sdk::PluginKind,
    pub generation_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_revision: Option<installation_revision::InstallationRevision>,
    pub contract_fingerprint: String,
    pub state: PluginInstallationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_generation_digest: Option<String>,
    #[serde(default)]
    pub active_session_leases: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_generation: Option<u64>,
    #[serde(default = "default_provider_replica_state")]
    pub replica_state: ProviderReplicaState,
    #[serde(default = "default_provider_materialization_state")]
    pub materialization_state: ProviderMaterializationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

const fn default_agent_plugin_kind() -> cowboy_plugin_sdk::PluginKind {
    cowboy_plugin_sdk::PluginKind::AgentProvider
}

const fn default_provider_replica_state() -> ProviderReplicaState {
    ProviderReplicaState::Absent
}

const fn default_provider_materialization_state() -> ProviderMaterializationState {
    ProviderMaterializationState::NotInstalled
}

/// Immutable Catalog-selected payload. The browser submits only Plugin id,
/// version, and optional digest; the Controller fills this complete envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesiredPlugin {
    pub release: cowboy_plugin_sdk::PluginRelease,
    pub package_base64: String,
    pub publisher_public_key: String,
    /// Exact serialized host bundle whose digest is bound by `release`.
    /// Schema-one releases omit both the release digest and these bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_bundle_base64: Option<String>,
}

/// Closed operations exposed by an installed Plugin host generation. The
/// Machine selects the signed argv for the operation; the Controller never
/// supplies an executable or filesystem path over the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginHostOperation {
    CollectUsage,
    ResetUsage,
    DecorateActivity,
    ExportTelemetry,
    ExportOtlp,
    /// A named portable account's idle renewal; only ever started by
    /// `RenewPortableCredential` (protocol 52).
    RenewCredential,
    /// A named portable account's document translation turn; only ever
    /// started by `TranslatePortableBlocks` (protocol 75).
    TranslateBlocks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAuthAction {
    Apply,
    Wipe,
}

/// Service-auth bundle encrypted to one enrolled Machine. The signature binds
/// every routing and cryptographic field; plaintext never enters this contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedProviderAuth {
    pub envelope_schema: u16,
    pub provider_id: String,
    #[serde(
        default,
        skip_serializing_if = "crate::provider_account::ProviderAccountId::is_default"
    )]
    pub account_id: crate::provider_account::ProviderAccountId,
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

impl SealedProviderAuth {
    #[must_use]
    pub fn proof(&self) -> Vec<u8> {
        let action = match self.action {
            ProviderAuthAction::Apply => "apply",
            ProviderAuthAction::Wipe => "wipe",
        };
        let fields = [
            self.envelope_schema.to_string(),
            self.provider_id.clone(),
            self.auth_generation.to_string(),
            self.auth_contract_fingerprint.clone(),
            self.projection_schema.clone(),
            action.to_owned(),
            self.ephemeral_public_key.clone(),
            self.nonce.clone(),
            self.ciphertext.clone(),
        ];
        let mut proof = b"cowboy-provider-auth-envelope-v1\n".to_vec();
        for field in fields {
            proof.extend_from_slice(field.len().to_string().as_bytes());
            proof.push(b':');
            proof.extend_from_slice(field.as_bytes());
            proof.push(b'\n');
        }
        // Preserve schema-one signatures byte-for-byte. Schema two binds the
        // account even when it is the legacy default; relabelling a signed
        // envelope can never move credentials into another account.
        if self.envelope_schema >= 2 {
            let account = self.account_id.as_str();
            proof.extend_from_slice(account.len().to_string().as_bytes());
            proof.push(b':');
            proof.extend_from_slice(account.as_bytes());
            proof.push(b'\n');
        }
        proof
    }

    /// Shared encryption AAD, kept beside the signed envelope to prevent
    /// Controller and Machine implementations from drifting.
    #[must_use]
    pub fn authentication_aad(&self) -> Vec<u8> {
        let action = match self.action {
            ProviderAuthAction::Apply => "apply",
            ProviderAuthAction::Wipe => "wipe",
        };
        let mut aad = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n",
            self.envelope_schema,
            self.provider_id,
            self.auth_generation,
            self.auth_contract_fingerprint,
            self.projection_schema,
            action
        )
        .into_bytes();
        if self.envelope_schema >= 2 {
            aad.extend_from_slice(self.account_id.as_str().as_bytes());
            aad.push(b'\n');
        }
        aad
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesiredComponent {
    pub id: ComponentId,
    pub version: String,
    pub generation: String,
    pub artifact_url: String,
    pub digest: String,
    #[serde(default)]
    pub artifact_format: ArtifactFormat,
    /// Relative executable path within an archive. Raw artifacts always use
    /// `bin` and leave this unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// Signed reader-only claim; it does not grant portable state admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_deletion_journal: Option<SessionDeletionReader>,
    /// Optional executable readiness check run against the staged generation
    /// before any active symlink changes. Automatic activation requires one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<ComponentProbe>,
    #[serde(default)]
    pub automatic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionDeletionReader {
    pub reader_schema: u32,
    pub writer_schema: u32,
}

impl DesiredComponent {
    #[cfg(any(feature = "full", feature = "machine-host"))]
    pub fn validate_session_deletion_declaration(&self) -> Result<(), &'static str> {
        let Some(reader) = &self.session_deletion_journal else {
            return Ok(());
        };
        if self.id.kind != ComponentKind::MachineHost || !self.id.slot.is_empty() {
            return Err("Session deletion declaration requires the singleton Machine host");
        }
        if reader.reader_schema != 1 || reader.writer_schema != 0 {
            return Err(
                "Session deletion declaration requires schema-1 reader and disabled writer",
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentProbe {
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_probe_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_probe_timeout_ms() -> u64 {
    10_000
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactFormat {
    #[default]
    Raw,
    TarGz,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderUsageEvent {
    #[serde(default = "default_provider_usage_schema_version")]
    pub schema_version: u16,
    pub producer_id: String,
    pub sequence: u64,
    pub occurred_at_ms: i64,
    pub account_fingerprint: String,
    pub provider: String,
    pub agent: String,
    pub model: String,
    #[serde(default = "unknown_provider_usage_dimension")]
    pub model_family: String,
    #[serde(default)]
    pub resolved_model: Option<String>,
    #[serde(default)]
    pub model_revision: Option<String>,
    #[serde(default = "unknown_provider_usage_dimension")]
    pub request_role: String,
    pub status: u16,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cache_hit_tokens: Option<u64>,
    pub cache_miss_tokens: Option<u64>,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub operation: String,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub protocol: String,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub client_protocol: String,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub upstream_protocol: String,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub translation_mode: String,
    #[serde(default = "unknown_provider_usage_dimension")]
    pub thinking_mode: String,
    #[serde(default = "unknown_provider_usage_dimension")]
    pub reasoning_effort: String,
    #[serde(default)]
    pub session_fingerprint: Option<String>,
    #[serde(default = "unattributed_provider_usage_dimension")]
    pub session_attribution: String,
    #[serde(default = "unattributed_provider_usage_dimension")]
    pub traffic_source: String,
    #[serde(default)]
    pub static_prefix_fingerprint: Option<String>,
    #[serde(default)]
    pub request_prefix_fingerprint: Option<String>,
    #[serde(default)]
    pub gateway_build: Option<String>,
    #[serde(default)]
    pub gateway_boot_id: Option<String>,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub cache_observation: String,
    #[serde(default)]
    pub usage_observed: Option<bool>,
    #[serde(default)]
    pub completed: Option<bool>,
    #[serde(default)]
    pub streaming: Option<bool>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub request_bytes: Option<u64>,
    #[serde(default)]
    pub input_item_count: Option<u64>,
    #[serde(default)]
    pub tool_count: Option<u64>,
    #[serde(default)]
    pub system_block_count: Option<u64>,
    #[serde(default)]
    pub has_previous_response_id: Option<bool>,
    #[serde(default)]
    pub compatibility_fixes: Option<u64>,
    #[serde(default = "interactive_provider_usage_dimension")]
    pub request_purpose: String,
    #[serde(default = "not_applicable_provider_usage_dimension")]
    pub cache_keepalive_outcome: String,
    #[serde(default)]
    pub cache_keepalive_algorithm: Option<String>,
    #[serde(default)]
    pub cache_keepalive_attempt: Option<u64>,
    #[serde(default)]
    pub cache_keepalive_interval_ms: Option<u64>,
    #[serde(default)]
    pub cache_keepalive_source_age_ms: Option<u64>,
    #[serde(default)]
    pub source_request_prefix_fingerprint: Option<String>,
    /// Billable server-side Search and Fetch calls of a `DeepSeek` request.
    /// Absent from producers that predate them, and then omitted on the wire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_requests: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_requests: Option<u64>,
}

// These bounds are deliberately above every supported model/request limit.
// They keep a compromised same-user producer from poisoning long-lived SQL
// aggregates while preserving headroom for future DeepSeek models.
pub const PROVIDER_USAGE_MAX_TOKENS: u64 = 10_000_000;
pub const PROVIDER_USAGE_MAX_DURATION_MS: u64 = 86_400_000;
pub const PROVIDER_USAGE_MAX_REQUEST_BYTES: u64 = 64 << 20;
pub const PROVIDER_USAGE_MAX_SHAPE_COUNT: u64 = 1_000_000;
pub const PROVIDER_USAGE_MAX_KEEPALIVE_MS: u64 = 604_800_000;
pub const PROVIDER_USAGE_MAX_SERVER_TOOL_REQUESTS: u64 = 100_000;

const fn default_provider_usage_schema_version() -> u16 {
    1
}

fn legacy_provider_usage_dimension() -> String {
    "legacy".to_owned()
}

fn unknown_provider_usage_dimension() -> String {
    "unknown".to_owned()
}

fn unattributed_provider_usage_dimension() -> String {
    "unattributed".to_owned()
}

fn interactive_provider_usage_dimension() -> String {
    "interactive".to_owned()
}

fn not_applicable_provider_usage_dimension() -> String {
    "not_applicable".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum MachineEvent {
    AccountAdmissionObserved {
        request_id: String,
        holder: Option<account_admission::Holder>,
        stopped: bool,
        detail: Option<String>,
    },
    McpTransportResponse {
        request_id: String,
        response: serde_json::Value,
    },
    /// Session source and output bypass ordinary Machine event history.
    ExecutionResponse {
        request_id: String,
        response: Box<execution::Response>,
    },
    /// A local gateway request for one installed parent grant. The Controller
    /// re-derives authority before acting; the grant id is only a handle.
    ManagedCall {
        request_id: String,
        grant: crate::managed_calls::protocol::Grant,
        action: Box<crate::managed_calls::protocol::Action>,
    },
    /// One session's memory request. The session's Provider, placement and
    /// memory switches are read from the Controller's own records.
    MemoryRelayRequest {
        request_id: String,
        session_id: String,
        #[serde(
            default,
            skip_serializing_if = "crate::session_agent_key::is_legacy_agent"
        )]
        agent_no: Option<u32>,
        request: memory_relay::Request,
    },
    /// A home Machine's answer to one `MachineCommand::MemoryRelay`.
    MemoryRelayResponse {
        request_id: String,
        response: memory_relay::Response,
    },
    Inventory {
        components: Vec<ComponentInventory>,
        /// Present only when the Machine has reloaded its workspace contract.
        /// Older Machines omit both workspace fields, so component-only
        /// refreshes must preserve the controller's current workspace set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspaces: Option<Vec<MachineWorkspace>>,
        /// Machine-owned identities for the roots in the same observation.
        /// Absent on older Machines; present entries are matched by id only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_identities: Option<Vec<WorkspaceRootIdentity>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_revision: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_owner: Option<projects::Owner>,
        observed_at_ms: i64,
    },
    #[serde(alias = "provider_inventory")]
    PluginInventory {
        #[serde(alias = "providers")]
        plugins: Vec<PluginInventory>,
        observed_at_ms: i64,
    },
    /// Periodic host observation; sent only at
    /// [`HOST_RESOURCES_PROTOCOL_VERSION`] or later.
    HostResources {
        resources: HostResources,
        observed_at_ms: i64,
    },
    ProviderCustodyRemoved {
        provider_id: String,
        account_id: crate::provider_account::ProviderAccountId,
        auth_generation: u64,
        allowed: bool,
    },
    ProviderAuthReceipt {
        request_id: String,
        provider_id: String,
        #[serde(
            default,
            skip_serializing_if = "crate::provider_account::ProviderAccountId::is_default"
        )]
        account_id: crate::provider_account::ProviderAccountId,
        auth_generation: u64,
        replica_state: ProviderReplicaState,
        materialization_state: ProviderMaterializationState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Native-owned credentials remain on the Machine. This event carries
    /// completion evidence only and never a portable credential bundle.
    NativeProfileCompleted {
        profile: crate::provider_account::NativeProfileReceipt,
    },
    /// Correlated metadata observation, never credentials or runtime authority.
    NativeProfileObserved {
        request_id: String,
        profile: Option<Box<crate::provider_account::NativeProfileReceipt>>,
    },
    /// Private reply to the requesting Controller; never retained as an event.
    NativeLoginExported {
        request_id: String,
        bundle: Option<Box<native_promotion::Bundle>>,
    },
    NativeLogoutObserved {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<account_admission::AccountBusy>,
        request_id: String,
        observation: Option<crate::provider_account::NativeLogoutObservation>,
    },
    LoginStopObserved {
        request_id: String,
        observation: Option<crate::provider_account::LoginStopObservation>,
    },
    WorkerExitObserved {
        request_id: String,
        observation: Option<crate::provider_account::WorkerExitObservation>,
    },
    /// The daemon's confirmation of an `AccountSandboxFence`, or the refusal
    /// that left it unconfirmed.
    AccountSandboxFenceObserved {
        request_id: String,
        observation: Option<crate::provider_account::AccountFenceObservation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The daemon's receipt of an `AccountSandboxRemove`, or the refusal that
    /// left it unconfirmed.
    AccountSandboxRemoveObserved {
        request_id: String,
        observation: Option<crate::provider_account::AccountRemoveObservation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    ColocatedWorkspacePrepared {
        request_id: String,
        preparation_id: String,
        session_id: String,
        outcome: colocated::Outcome,
    },
    /// Receipt for `MachineCommand::PurgeNativeConversation`.
    NativeConversationPurged {
        request_id: String,
        observation: Option<crate::provider_account::NativeConversationPurgeObservation>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Passive, lease-bound output availability from the command's Target.
    BackgroundCommandProgress {
        command_id: String,
        session_id: String,
        total_bytes: u64,
        output_evicted: bool,
    },
    /// Reply to `MachineCommand::BackgroundCommand` (Machine 57+).
    BackgroundCommandResponse {
        request_id: String,
        response: Box<background_command::Response>,
    },
    /// Unsolicited terminal report when a background command exits or expires.
    BackgroundCommandTerminal {
        report: Box<background_command::TerminalReport>,
    },
    /// Capability update emitted when background-command self-probe converges.
    BackgroundCommandCapability {
        capability: background_command::Capability,
        observed_at_ms: i64,
    },
    /// Reply to `MachineCommand::Workflow` (Machine 60+).
    WorkflowResponse {
        request_id: String,
        response: Box<workflow::Response>,
    },
    /// Target-initiated RPC from a running Python workflow over its local bridge.
    WorkflowRpc {
        workflow_id: String,
        run_incarnation: String,
        rpc_id: String,
        request: Box<workflow::RpcRequest>,
    },
    /// Unsolicited terminal report when a workflow exits, expires, or stops.
    WorkflowTerminal {
        report: Box<workflow::TerminalReport>,
    },
    /// Capability update emitted when Target workflow containment self-probe converges.
    WorkflowCapability {
        capability: workflow::Capability,
        observed_at_ms: i64,
    },
    NativeBindingPrepared {
        request_id: String,
        binding: Option<Box<crate::provider_account::PreparedBinding>>,
    },
    /// A temporary login executor returns a portable typed bundle to the
    /// Service. Values are base64 so JSON never guesses text/binary encoding.
    ServiceAuthCandidate {
        request_id: String,
        provider_id: String,
        #[serde(
            default,
            skip_serializing_if = "crate::provider_account::ProviderAccountId::is_default"
        )]
        account_id: crate::provider_account::ProviderAccountId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native_identity: Option<crate::provider_account::NativeIdentity>,
        auth_method: String,
        provider_version: String,
        generation_digest: String,
        auth_contract_fingerprint: String,
        portable_schema: String,
        bundle: std::collections::BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_label: Option<String>,
    },
    /// A Provider rotated a credential inside its Machine-local projection.
    /// The Controller accepts it only as a compare-and-swap against the exact
    /// Service generation named here; credential values never enter event
    /// history, logs, or ordinary Cowboy storage.
    ProviderAuthRefreshCandidate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native_identity: Option<crate::provider_account::NativeIdentity>,
        request_id: String,
        provider_id: String,
        #[serde(
            default,
            skip_serializing_if = "crate::provider_account::ProviderAccountId::is_default"
        )]
        account_id: crate::provider_account::ProviderAccountId,
        expected_generation: u64,
        provider_version: String,
        generation_digest: String,
        auth_contract_fingerprint: String,
        portable_schema: String,
        auth_method: String,
        bundle: std::collections::BTreeMap<String, String>,
    },
    CommandResult {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<account_admission::AccountBusy>,
        request_id: String,
        accepted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    PluginUninstallStep {
        request_id: String,
        observation: Box<plugin_step::StepObservation>,
    },
    PluginInstallationTarget {
        request_id: String,
        observation: Box<plugin_install::InstallTargetObservation>,
    },
    PluginInstallationStep {
        request_id: String,
        observation: Box<plugin_install::InstallObservation>,
    },
    PluginUninstallRecovery {
        request_id: String,
        observation: Box<plugin_recovery::RecoveryObservation>,
    },
    TelemetryBindingObservation {
        request_id: String,
        observation: Box<telemetry_binding::BindingObservation>,
    },
    TelemetryBindingCommitted {
        request_id: String,
        result: Box<telemetry_binding::BindingCommitResult>,
    },
    TelemetryBindingRecovered {
        request_id: String,
        result: Box<telemetry_recovery::RecoveryResult>,
    },
    TelemetryRecoveryObservation {
        request_id: String,
        observation: Box<telemetry_recovery::RecoveryObservation>,
    },
    TelemetryRecoveryAuditObservation {
        request_id: String,
        observation: Box<telemetry_recovery_audit::RecoveryAuditObservation>,
    },
    TelemetryExported {
        request_id: String,
        /// None means the request was invalid before a digest could be bound.
        receipt: Option<Box<telemetry_export::ExportReceipt>>,
    },
    /// Sensitive Plugin output is correlated directly to the requester and
    /// must not enter the ordinary Machine event history.
    PluginHostResponse {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<account_admission::AccountBusy>,
        request_id: String,
        accepted: bool,
        /// False only when the Machine can prove no Plugin process started.
        /// A reply without the field may follow a started process: it reads
        /// as started, never as proof that nothing ran.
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
        #[serde(default)]
        input_required: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_label: Option<String>,
        #[serde(default)]
        secret_input: bool,
        expires_at_ms: i64,
    },
    LoginState {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        busy: Option<account_admission::AccountBusy>,
        request_id: String,
        provider: String,
        state: AuthState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        account_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    AdapterResponse {
        request_id: String,
        accepted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// A closed, machine-readable reason the Machine refused before doing
        /// any work. Free-text `detail` stays a diagnostic; only this typed
        /// value may change Controller state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refusal: Option<AdapterRefusal>,
    },
    ProviderUsageBatch {
        producer_id: String,
        first_sequence: u64,
        last_sequence: u64,
        events: Vec<ProviderUsageEvent>,
    },
    /// Machine browser observation: instance state or capability. Never pixels,
    /// input or page content.
    Browser { browser: machine_browser::Event },
}

mod frame;
pub use frame::{MachineFrame, negotiate};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_login_and_cleanup_require_account_aware_peers() {
        for value in [
            serde_json::json!({"command":"begin_login", "request_id":"r", "provider":"claude-code", "auth_method":"claude-account"}),
            serde_json::json!({"command":"finalize_provider_auth_candidate", "request_id":"r", "provider_id":"claude-code", "auth_method":"claude-account", "candidate_request_id":"candidate"}),
        ] {
            let legacy: MachineCommand = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(legacy.minimum_protocol(), 3);
            assert!(
                serde_json::to_value(legacy)
                    .unwrap()
                    .get("account_id")
                    .is_none()
            );
            let mut named = value;
            named["account_id"] = serde_json::json!("11111111-1111-4111-8111-111111111111");
            let command: MachineCommand = serde_json::from_value(named.clone()).unwrap();
            assert_eq!(
                command.minimum_protocol(),
                PROVIDER_ACCOUNT_PROTOCOL_VERSION
            );
            let current = negotiate(1, MACHINE_PROTOCOL_VERSION, 1, MACHINE_PROTOCOL_VERSION)
                .expect("current peers overlap");
            let legacy = negotiate(1, MACHINE_PROTOCOL_VERSION, 1, 35)
                .expect("legacy peers retain their default-account connection");
            assert!(command.minimum_protocol() <= current);
            assert!(command.minimum_protocol() > legacy);
            assert_eq!(
                serde_json::to_value(command).unwrap()["account_id"],
                named["account_id"]
            );
        }
    }

    #[test]
    fn a_browser_open_with_a_network_policy_needs_a_policy_aware_machine() {
        let open = |network: serde_json::Value| {
            let mut value = serde_json::json!({"command":"browser","request_id":"r",
                "browser":{"kind":"open","account_id":"11111111-1111-4111-8111-111111111111",
                    "instance_id":"inst-1","purpose":{"kind":"tab"},
                    "viewport":{"width":1280,"height":800,"scale":1}}});
            if !network.is_null() {
                value["browser"]["network"] = network;
            }
            serde_json::from_value::<MachineCommand>(value).unwrap()
        };
        assert_eq!(
            open(serde_json::Value::Null).minimum_protocol(),
            MACHINE_BROWSER_PROTOCOL_VERSION
        );
        assert_eq!(
            open(serde_json::json!("ipv4_only_v1")).minimum_protocol(),
            MACHINE_BROWSER_NETWORK_PROTOCOL_VERSION
        );
        const {
            assert!(MACHINE_BROWSER_NETWORK_PROTOCOL_VERSION <= MACHINE_PROTOCOL_VERSION);
            assert!(
                MACHINE_BROWSER_NETWORK_PROTOCOL_VERSION > PORTABLE_SUBSCRIPTION_PROTOCOL_VERSION
            );
        }
    }

    #[test]
    fn account_fences_need_fence_aware_machines() {
        let value = serde_json::json!({"command":"account_sandbox_fence","request_id":"r",
            "fence":{"operation_id":"op","provider_id":"antigravity",
                "account_id":"11111111-1111-4111-8111-111111111111","action":"stop"}});
        let command: MachineCommand = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(command.minimum_protocol(), ACCOUNT_FENCE_PROTOCOL_VERSION);
        const {
            assert!(ACCOUNT_FENCE_PROTOCOL_VERSION <= MACHINE_PROTOCOL_VERSION);
            assert!(ACCOUNT_FENCE_PROTOCOL_VERSION > PORTABLE_SUBSCRIPTION_PROTOCOL_VERSION);
        }
        assert_eq!(serde_json::to_value(command).unwrap(), value);
        let observed: MachineEvent = serde_json::from_value(serde_json::json!({
            "event":"account_sandbox_fence_observed","request_id":"r","observation":null,
            "detail":"units still running"}))
        .unwrap();
        assert!(matches!(
            observed,
            MachineEvent::AccountSandboxFenceObserved {
                detail: Some(_),
                ..
            }
        ));
        let ordered = serde_json::json!({"command":"account_sandbox_fence","request_id":"r",
            "fence":{"operation_id":"op","provider_id":"antigravity",
                "account_id":"11111111-1111-4111-8111-111111111111","action":"admit",
                "revision":7}});
        let command: MachineCommand = serde_json::from_value(ordered.clone()).unwrap();
        assert_eq!(serde_json::to_value(command).unwrap(), ordered);
    }

    #[test]
    fn account_removals_need_protocol_48() {
        let account = "11111111-1111-4111-8111-111111111111";
        let value = serde_json::json!({"command":"account_sandbox_remove","request_id":"r",
            "remove":{"operation_id":"op","provider_id":"antigravity","account_id":account}});
        let command: MachineCommand = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(command.minimum_protocol(), ACCOUNT_FENCE_PROTOCOL_VERSION);
        assert_eq!(serde_json::to_value(command).unwrap(), value);
        let removed: MachineEvent = serde_json::from_value(serde_json::json!({
            "event":"account_sandbox_remove_observed","request_id":"r","observation":null,
            "detail":"precondition"}))
        .unwrap();
        assert!(matches!(
            removed,
            MachineEvent::AccountSandboxRemoveObserved {
                detail: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn machine_protocol_negotiates_overlap_only() {
        assert_eq!(negotiate(1, 2, 2, 3), Some(2));
        assert_eq!(negotiate(1, 1, 2, 2), None);
        assert_eq!(negotiate(1, MACHINE_PROTOCOL_VERSION, 1, 5), Some(5));
    }

    #[test]
    fn explicit_execution_recovery_requires_its_own_protocol_floor() {
        let request = execution::Request {
            service_id: "service".into(),
            machine_id: "hawk".into(),
            action: execution::Action::Recover {
                session_id: "session".into(),
                intent: Box::new(crate::execution_environment::RecoveryV1 {
                    schema: 1,
                    phase: "recovering".into(),
                    operation_id: "repair-1".into(),
                    previous: crate::execution_environment::fixture().decode().unwrap(),
                }),
            },
        };
        let command = MachineCommand::Execution {
            request_id: "request".into(),
            request: Box::new(request),
        };
        assert_eq!(command.minimum_protocol(), 27);
        assert!(command.minimum_protocol() > 26);
        let encoded = serde_json::to_value(&command).unwrap();
        assert_eq!(
            serde_json::from_value::<MachineCommand>(encoded).unwrap(),
            command
        );
    }

    #[test]
    fn image_rounds_require_both_peers_to_understand_images() {
        let mut round = crate::managed_calls::protocol::ChildRound {
            child_session_id: "image-child".into(),
            parent_session_id: "parent".into(),
            call_id: "image-call".into(),
            workspace_id: "project".into(),
            source_cwd: "/workspace".into(),
            files: vec![],
            output_schema: None,
            profile: cowboy_provider_sdk::ManagedRuntimeProfile::ImageV1,
            documents: Vec::new(),
        };
        let command = |round| MachineCommand::Execution {
            request_id: "request".into(),
            request: Box::new(execution::Request {
                service_id: "service".into(),
                machine_id: "hawk".into(),
                action: execution::Action::PrepareManagedRound {
                    round: Box::new(round),
                },
            }),
        };
        assert_eq!(command(round.clone()).minimum_protocol(), 33);
        round.profile = cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1;
        assert!(command(round).minimum_protocol() < 33);
    }

    #[test]
    fn provider_refresh_candidate_survives_the_protocol_eight_addition() {
        assert_eq!(negotiate(1, MACHINE_PROTOCOL_VERSION, 1, 8), Some(8));
        let event = MachineEvent::ProviderAuthRefreshCandidate {
            native_identity: None,
            request_id: "refresh-1".to_owned(),
            provider_id: "grok".to_owned(),
            account_id: crate::provider_account::ProviderAccountId::default(),
            expected_generation: 3,
            provider_version: "1.1.8".to_owned(),
            generation_digest: "sha256:release".to_owned(),
            auth_contract_fingerprint: "sha256:contract".to_owned(),
            portable_schema: "grok-auth-v1".to_owned(),
            auth_method: "xai-account".to_owned(),
            bundle: std::collections::BTreeMap::from([(
                "auth_json".to_owned(),
                "c2VhbGVk".to_owned(),
            )]),
        };
        let encoded = serde_json::to_value(&event).unwrap();
        assert_eq!(encoded["event"], "provider_auth_refresh_candidate");
        assert!(encoded.get("native_identity").is_none());
        assert!(
            encoded.get("account_id").is_none(),
            "legacy wire shape stays unchanged"
        );
        assert_eq!(
            serde_json::from_value::<MachineEvent>(encoded).unwrap(),
            event
        );
    }

    #[test]
    fn plugin_install_and_exact_host_invocation_require_protocol_seven() {
        let command = MachineCommand::InvokePluginHost {
            request_id: "usage-1".to_owned(),
            plugin_id: "codex".to_owned(),
            plugin_version: "1.2.3".to_owned(),
            generation_digest: format!("sha256:{}", "ab".repeat(32)),
            auth_generation: Some(4),
            operation: PluginHostOperation::CollectUsage,
            payload: serde_json::json!({ "provider": "openai" }),
        };
        assert_eq!(
            command.minimum_protocol(),
            PLUGIN_HOST_EXECUTION_PROTOCOL_VERSION
        );
        let encoded = serde_json::to_value(&command).unwrap();
        assert_eq!(encoded["command"], "invoke_plugin_host");
        assert_eq!(encoded["operation"], "collect_usage");
        assert_eq!(
            serde_json::from_value::<MachineCommand>(encoded).unwrap(),
            command
        );
        let mut telemetry = serde_json::to_value(&command).unwrap();
        telemetry["operation"] = "export_telemetry".into();
        let telemetry: MachineCommand = serde_json::from_value(telemetry).unwrap();
        assert_eq!(
            telemetry.minimum_protocol(),
            TELEMETRY_PLUGIN_PROTOCOL_VERSION
        );
        let mut otlp = serde_json::to_value(&telemetry).unwrap();
        otlp["operation"] = "export_otlp".into();
        let otlp: MachineCommand = serde_json::from_value(otlp).unwrap();
        assert_eq!(otlp.minimum_protocol(), OTLP_PLUGIN_PROTOCOL_VERSION);

        let install = MachineCommand::InstallPlugin {
            request_id: "install-1".to_owned(),
            plugin: Box::new(DesiredPlugin {
                release: cowboy_plugin_sdk::PluginRelease {
                    release_schema: 2,
                    plugin_id: "codex".to_owned(),
                    plugin_version: "1.2.3".to_owned(),
                    plugin_kind: cowboy_plugin_sdk::PluginKind::AgentProvider,
                    package_digest: format!("sha256:{}", "01".repeat(32)),
                    artifact_digest: format!("sha256:{}", "02".repeat(32)),
                    artifact_url: "https://example.invalid/codex".to_owned(),
                    publisher: "cowboy-project".to_owned(),
                    contract_fingerprint: format!("sha256:{}", "03".repeat(32)),
                    component_release: "1.0.0".to_owned(),
                    host_bundle_digest: Some(format!("sha256:{}", "04".repeat(32))),
                    signature: "signature".to_owned(),
                    supported_platforms: Vec::new(),
                    runtime_artifacts: Vec::new(),
                },
                package_base64: "e30=".to_owned(),
                publisher_public_key: "key".to_owned(),
                host_bundle_base64: Some("e30=".to_owned()),
            }),
        };
        assert_eq!(
            install.minimum_protocol(),
            PLUGIN_HOST_EXECUTION_PROTOCOL_VERSION
        );
    }

    #[test]
    fn old_raw_component_manifest_keeps_its_additive_defaults() {
        let component: DesiredComponent = serde_json::from_value(serde_json::json!({
            "id": { "kind": "provider_cli", "slot": "codex" },
            "version": "1",
            "generation": "1",
            "artifact_url": "https://example.invalid/codex",
            "digest": "00",
            "automatic": false
        }))
        .unwrap();
        assert_eq!(component.artifact_format, ArtifactFormat::Raw);
        assert_eq!(component.entrypoint, None);
        assert_eq!(component.probe, None);
    }

    #[test]
    fn old_component_inventory_does_not_claim_release_freshness() {
        let component: ComponentInventory = serde_json::from_value(serde_json::json!({
            "id": { "kind": "provider_cli", "slot": "codex" },
            "state": "active",
            "version": "0.145.0",
            "generation": "",
            "digest": "",
            "active_leases": 0
        }))
        .unwrap();
        assert_eq!(component.update, None);
    }

    #[test]
    fn old_inventory_event_preserves_the_existing_workspace_contract() {
        let event: MachineEvent = serde_json::from_value(serde_json::json!({
            "event": "inventory",
            "components": [],
            "observed_at_ms": 1
        }))
        .unwrap();
        assert!(matches!(
            event,
            MachineEvent::Inventory {
                workspaces: None,
                workspace_revision: None,
                workspace_owner: None,
                ..
            }
        ));
    }

    #[test]
    fn old_provider_inventory_event_maps_to_plugin_inventory() {
        let event: MachineEvent = serde_json::from_value(serde_json::json!({
            "event": "provider_inventory",
            "providers": [{
                "provider_id": "codex",
                "provider_version": "1.1.2",
                "generation_digest": "sha256:0123456789abcdef",
                "contract_fingerprint": "legacy-contract",
                "state": "active",
                "active_session_leases": 2,
                "replica_state": "absent",
                "materialization_state": "not_installed"
            }],
            "observed_at_ms": 1
        }))
        .unwrap();
        assert!(matches!(
            event,
            MachineEvent::PluginInventory { plugins, .. }
                if plugins.len() == 1
                    && plugins[0].plugin_id == "codex"
                    && plugins[0].plugin_kind == cowboy_plugin_sdk::PluginKind::AgentProvider
        ));
    }

    #[test]
    fn old_login_challenge_defaults_to_browser_only_completion() {
        let event: MachineEvent = serde_json::from_value(serde_json::json!({
            "event": "login_challenge",
            "request_id": "login-1",
            "provider": "codex",
            "verification_url": "https://example.invalid/device",
            "user_code": "ABCD-EFGH",
            "expires_at_ms": 1
        }))
        .unwrap();
        assert!(matches!(
            event,
            MachineEvent::LoginChallenge {
                input_required: false,
                ..
            }
        ));
    }

    #[test]
    fn old_machine_hello_defaults_to_a_safe_single_session_capacity() {
        let hello: MachineHello = serde_json::from_value(serde_json::json!({
            "machine_id": "old",
            "display_name": "Old Machine",
            "platform": "linux",
            "arch": "x86_64",
            "connection_mode": "outbound_tls",
            "min_protocol": 1,
            "max_protocol": 1,
            "min_runtime_protocol": 1,
            "max_runtime_protocol": 1,
            "host_build": "old"
        }))
        .unwrap();
        assert_eq!(hello.capacity.max_sessions, 1);
        assert!(!hello.capacity.draining);
        assert!(hello.provider_contracts.is_none());
        assert!(hello.plugin_contracts.is_none());
    }

    #[test]
    fn signed_provider_inventory_keeps_contract_four() {
        let inventory = cowboy_provider_sdk::ProviderContractInventory::current_machine();
        assert_eq!(inventory.provider_sdk_version, "3.11.0");
        assert_eq!(
            (inventory.min_package_schema, inventory.max_package_schema),
            (2, 3)
        );
        assert_eq!(
            (
                inventory.min_runtime_binding_schema,
                inventory.max_runtime_binding_schema
            ),
            (2, 2)
        );
        assert_eq!(inventory.machine_contract, 4);
        let mut hello:MachineHello=serde_json::from_value(serde_json::json!({
            "machine_id":"hawk","display_name":"Hawk","platform":"linux","arch":"x86_64",
            "connection_mode":"local_uds","min_protocol":3,"max_protocol":79,"min_runtime_protocol":1,
            "max_runtime_protocol":3,"host_build":"reader","provider_contracts":inventory
        })).unwrap();
        let proof = challenge_proof_v3("id", "nonce", 42, &hello);
        let decoded: MachineHello =
            serde_json::from_slice(&serde_json::to_vec(&hello).unwrap()).unwrap();
        assert_eq!(challenge_proof_v3("id", "nonce", 42, &decoded), proof);
        hello
            .provider_contracts
            .as_mut()
            .unwrap()
            .max_package_schema = 2;
        assert_ne!(challenge_proof_v3("id", "nonce", 42, &hello), proof);
        let mut invalid = serde_json::to_value(inventory).unwrap();
        invalid["max_auth_schema"] = serde_json::json!(2);
        assert!(
            serde_json::from_value::<cowboy_provider_sdk::ProviderContractInventory>(invalid)
                .is_err()
        );
    }

    #[test]
    fn machine_hello_accepts_legacy_provider_contract_inventory() {
        let hello: MachineHello = serde_json::from_value(serde_json::json!({
            "machine_id": "hawk",
            "display_name": "Hawk",
            "platform": "linux",
            "arch": "x86_64",
            "connection_mode": "local_uds",
            "min_protocol": 3,
            "max_protocol": 4,
            "min_runtime_protocol": 1,
            "max_runtime_protocol": 3,
            "host_build": "legacy-machine",
            "provider_contracts": {
                "provider_sdk_version": "3.1.0",
                "min_package_schema": 2,
                "max_package_schema": 2,
                "min_release_schema": 2,
                "max_release_schema": 2,
                "min_ui_schema": 1,
                "max_ui_schema": 2,
                "min_host_schema": 1,
                "max_host_schema": 2,
                "machine_contract": 4
            }
        }))
        .unwrap();
        let contracts = hello.provider_contracts.clone().unwrap();
        assert_eq!(contracts.min_runtime_binding_schema, 2);
        assert_eq!(contracts.max_runtime_binding_schema, 2);

        let legacy_proof = challenge_proof_v2("id", "nonce", 42, &hello);
        let mut current = hello;
        current.provider_contracts = Some(contracts);
        assert_eq!(
            legacy_proof,
            challenge_proof_v2("id", "nonce", 42, &current)
        );
    }

    #[test]
    fn hello_contract_omits_remote_auth_for_local_uds() {
        let frame = MachineFrame::Hello {
            hello: MachineHello {
                serialized_accounts: Vec::new(),
                machine_id: "local".to_owned(),
                display_name: "Hawk".to_owned(),
                platform: Platform::Linux,
                arch: "x86_64".to_owned(),
                connection_mode: ConnectionMode::LocalUds,
                min_protocol: 1,
                max_protocol: 1,
                min_runtime_protocol: 1,
                max_runtime_protocol: 1,
                host_build: "test".to_owned(),
                challenge_id: None,
                challenge_signature: None,
                encryption_public_key: None,
                components: Vec::new(),
                plugins: Vec::new(),
                provider_contracts: None,
                plugin_contracts: None,
                workspaces: Vec::new(),
                workspace_identities: Vec::new(),
                workspace_revision: None,
                workspace_owner: None,
                capacity: MachineCapacity::default(),
                browser: None,
                background_commands: None,
            },
        };
        let value = serde_json::to_value(frame).expect("serialize machine hello");
        assert_eq!(value["type"], "hello");
        assert_eq!(value["hello"]["connection_mode"], "local_uds");
        assert!(value["hello"].get("challenge_id").is_none());
    }

    #[test]
    fn zed_server_slots_allow_exact_versions_to_coexist() {
        let inventory = ["1.13.0", "1.14.0"]
            .into_iter()
            .map(|version| ComponentInventory {
                id: ComponentId {
                    kind: ComponentKind::ZedServer,
                    slot: version.to_owned(),
                },
                state: ComponentState::Active,
                version: version.to_owned(),
                generation: format!("zed-{version}"),
                digest: format!("sha256:{version}"),
                rollback_generation: None,
                active_leases: 1,
                auth: None,
                detail: None,
                update: None,
                superseded_by: None,
            })
            .collect::<Vec<_>>();
        let json = serde_json::to_value(inventory).expect("serialize inventory");
        assert_eq!(json[0]["id"]["slot"], "1.13.0");
        assert_eq!(json[1]["id"]["slot"], "1.14.0");
    }
    #[test]
    fn native_conversation_purge_command_and_event_gate_on_protocol_56() {
        let purge = crate::provider_account::NativeConversationPurgeRequest {
            operation_id: "native-purge-1".into(),
            provider_id: "antigravity".into(),
            account_id: uuid::Uuid::new_v4().to_string().try_into().unwrap(),
            source_session_id: "sess-1".into(),
            native_conversation_id: uuid::Uuid::new_v4().to_string(),
            attempt: 1,
        };
        let command = MachineCommand::PurgeNativeConversation {
            request_id: "req-purge-1".into(),
            purge: purge.clone(),
        };
        assert_eq!(
            command.minimum_protocol(),
            NATIVE_CONVERSATION_PURGE_PROTOCOL_VERSION
        );
        const { assert!(NATIVE_CONVERSATION_PURGE_PROTOCOL_VERSION <= MACHINE_PROTOCOL_VERSION) };
        let event = MachineEvent::NativeConversationPurged {
            request_id: "req-purge-1".into(),
            observation: Some(
                crate::provider_account::NativeConversationPurgeObservation {
                    request: purge,
                    outcome: crate::provider_account::NativeConversationPurgeOutcome::Purged,
                    detail: None,
                },
            ),
            detail: None,
        };
        let decoded: MachineEvent =
            serde_json::from_slice(&serde_json::to_vec(&event).unwrap()).unwrap();
        assert_eq!(decoded, event);
    }

    #[test]
    fn background_command_and_events_gate_on_protocol_57() {
        let command = MachineCommand::BackgroundCommand {
            request_id: "req-bg-1".into(),
            request: Box::new(background_command::Command::Start {
                command_id: "bg-1".into(),
                session_id: "sess-1".into(),
                account_id: String::new(),
                workspace_root: "/srv/storage/work".into(),
                source_path: None,
                cwd: None,
                command: "echo hi".into(),
                deadline_ms: 1_800_000_000_000,
            }),
        };
        assert_eq!(
            command.minimum_protocol(),
            BACKGROUND_COMMANDS_PROTOCOL_VERSION
        );
        const { assert!(BACKGROUND_COMMANDS_PROTOCOL_VERSION <= MACHINE_PROTOCOL_VERSION) };
        let event = MachineEvent::BackgroundCommandTerminal {
            report: Box::new(background_command::TerminalReport {
                command_id: "bg-1".into(),
                session_id: "sess-1".into(),
                status: background_command::TerminalStatus::Completed,
                exit_code: Some(0),
                reason: None,
                cleanup_confirmed: true,
                output_tail: "hi\n".into(),
                output_total_bytes: 3,
                output_truncated: false,
                finished_at_ms: 1_800_000_001_000,
            }),
        };
        let decoded: MachineEvent =
            serde_json::from_slice(&serde_json::to_vec(&event).unwrap()).unwrap();
        assert_eq!(decoded, event);
    }

    #[test]
    fn memory_relay_experiment_fields_gate_on_protocol_62() {
        #[derive(Debug, Deserialize, PartialEq, Eq)]
        #[serde(deny_unknown_fields)]
        struct LegacyIdentity {
            provider: String,
            session: String,
            machine: String,
            workspace: Option<String>,
        }

        let base_identity = memory_relay::Identity {
            provider: "antigravity".into(),
            session: "sess-1".into(),
            machine: "hawk".into(),
            workspace: Some("columbus".into()),
            surface_id: None,
        };
        let base_request = memory_relay::Request {
            path: "/mcp".into(),
            body: "{}".into(),
            headers: Vec::new(),
        };
        let baseline = MachineCommand::MemoryRelay {
            request_id: "mem-1".into(),
            identity: base_identity.clone(),
            request: base_request.clone(),
        };
        assert_eq!(baseline.minimum_protocol(), MEMORY_RELAY_PROTOCOL_VERSION);
        let wire_identity = serde_json::to_value(&base_identity).unwrap();
        assert!(wire_identity.get("surface_id").is_none());
        let decoded_legacy: LegacyIdentity = serde_json::from_value(wire_identity).unwrap();
        assert_eq!(decoded_legacy.session, "sess-1");

        let with_surface = MachineCommand::MemoryRelay {
            request_id: "mem-2".into(),
            identity: memory_relay::Identity {
                surface_id: Some("direct_v1".into()),
                ..base_identity.clone()
            },
            request: base_request.clone(),
        };
        assert_eq!(
            with_surface.minimum_protocol(),
            EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION
        );
        // Upgraded protocol-62 Machine still accepts MemoryRelay with surface_id
        // from a base protocol-60/61 Controller without dropping the WebSocket.
        assert_eq!(
            with_surface.minimum_receive_protocol(),
            MEMORY_RELAY_PROTOCOL_VERSION
        );
        assert!(with_surface.minimum_receive_protocol() <= WORKFLOWS_PROTOCOL_VERSION);

        let with_unified_v2 = MachineCommand::MemoryRelay {
            request_id: "mem-2b".into(),
            identity: memory_relay::Identity {
                surface_id: Some("direct_v2".into()),
                ..base_identity.clone()
            },
            request: base_request,
        };
        assert_eq!(
            with_unified_v2.minimum_protocol(),
            UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION
        );
        const {
            assert!(UNIFIED_MATRIX_SURFACE_PROTOCOL_VERSION <= MACHINE_PROTOCOL_VERSION);
        }

        let with_direct_path = MachineCommand::MemoryRelay {
            request_id: "mem-3".into(),
            identity: base_identity,
            request: memory_relay::Request {
                path: "/mcp/direct".into(),
                body: "{}".into(),
                headers: Vec::new(),
            },
        };
        assert_eq!(
            with_direct_path.minimum_protocol(),
            EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION
        );
        assert_eq!(
            with_direct_path.minimum_receive_protocol(),
            MEMORY_RELAY_PROTOCOL_VERSION
        );
        assert!(with_direct_path.minimum_receive_protocol() <= WORKFLOWS_PROTOCOL_VERSION);

        const {
            assert!(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION <= MACHINE_PROTOCOL_VERSION);
            assert!(EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION > WORKFLOWS_PROTOCOL_VERSION);
        }
    }
}

#[cfg(test)]
mod reader_tests {
    use super::account_scope::{Inbound, Scope};
    use cowboy_provider_sdk::backend::Custody;
    use serde_json::json;

    #[test]
    fn claude_subscription_legacy_and_explicit_custody_matrix() {
        let evidence = Scope {
            backend_id: "claude-code.anthropic".into(),
            custody: Custody::MachineNative,
        };
        for mut fixture in [
            json!({}),
            json!({"backend_id":"claude-code.anthropic","custody":"machine_native"}),
        ] {
            let pair = Scope::take(&mut fixture, 76).unwrap();
            assert_eq!(
                Scope::resolve("claude-code", &evidence, true, pair.as_ref()).unwrap(),
                evidence
            );
            assert_eq!(
                Scope::resolve("claude-code", &evidence, false, pair.as_ref()).is_ok(),
                pair.is_some()
            );
        }
        for mut fixture in [
            json!({"backend_id":"claude-code.anthropic"}),
            json!({"custody":"machine_native"}),
            json!({"backend_id":"claude-code.anthropic","custody":null}),
            json!({"backend_id":"claude-code.anthropic","custody":"unknown"}),
            json!({"backend_id":"claude-code.anthropic","custody":"portable"}),
            json!({"backend_id":"claude-code.deepseek","custody":"machine_native"}),
        ] {
            assert!(
                Scope::take(&mut fixture, 76)
                    .and_then(|pair| Scope::resolve("claude-code", &evidence, true, pair.as_ref()))
                    .is_err()
            );
        }
    }

    #[test]
    fn backend_custody_proof_vectors() {
        let raw = json!({"envelope_schema":3,"provider_id":"codex","account_id":"11111111-1111-4111-8111-111111111111",
            "backend_id":"codex.openai","custody":"portable","auth_generation":1,"auth_contract_fingerprint":"f",
            "projection_schema":"p","action":"apply","ephemeral_public_key":"e","nonce":"n","ciphertext":"c","service_public_key":"s","signature":"sig"});
        let signed = Inbound::sealed(raw.clone(), 76).unwrap();
        assert_ne!(signed.proof(), signed.aad());
        for field in [
            "backend_id",
            "custody",
            "account_id",
            "provider_id",
            "auth_generation",
            "auth_contract_fingerprint",
            "projection_schema",
            "action",
            "service_public_key",
            "ephemeral_public_key",
            "nonce",
            "ciphertext",
        ] {
            let mut item = raw.clone();
            item[field] = match field {
                "backend_id" => json!("codex.other"),
                "custody" => json!("machine_native"),
                "account_id" => json!("default"),
                "auth_generation" => json!(2),
                "action" => json!("wipe"),
                _ => json!("other"),
            };
            assert_ne!(signed.proof(), Inbound::sealed(item, 76).unwrap().proof());
        }
        for version in [1, 2, 4] {
            let mut down = raw.clone();
            down["envelope_schema"] = json!(version);
            assert!(Inbound::sealed(down, 76).is_err());
        }
        let mut old = raw;
        old.as_object_mut().unwrap().remove("backend_id");
        old.as_object_mut().unwrap().remove("custody");
        assert!(Inbound::sealed(old.clone(), 76).is_err());
        old["envelope_schema"] = json!(2);
        let legacy = Inbound::sealed(old, 75).unwrap();
        assert_eq!(legacy.proof(), legacy.legacy.proof());
        assert_eq!(legacy.aad(), legacy.legacy.authentication_aad());
    }
}
