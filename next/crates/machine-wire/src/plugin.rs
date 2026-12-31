//! Protocol 81 subset copied from Matrix 68e580ad7ad79c634f211474a3e522253b27a265.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum OperatingSystem {
    Linux,
    Macos,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Architecture {
    X86_64,
    Aarch64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PlatformTarget {
    pub os: OperatingSystem,
    pub architecture: Architecture,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ProviderContractInventory {
    pub provider_sdk_version: String,
    pub min_package_schema: u16,
    pub max_package_schema: u16,
    pub min_runtime_binding_schema: u16,
    pub max_runtime_binding_schema: u16,
    pub min_ui_schema: u16,
    pub max_ui_schema: u16,
    pub min_host_schema: u16,
    pub max_host_schema: u16,
    pub machine_contract: u16,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ProviderBehaviorContract {
    pub schema_version: u16,
    pub permission: PermissionBehavior,
    pub session: SessionBehavior,
    pub turn_end: TurnEndBehavior,
    pub configuration: ConfigurationBehavior,
    pub default_preferences: BTreeMap<String, LiteralValue>,
    pub error_rules: Vec<RuntimeErrorRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionBehavior>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PermissionBehavior {
    PortableV1,
    AcpConfigFullAccessV1,
    AcpSessionModeBypassPermissionsV1,
    AcpSessionModeYoloV1,
    XaiSessionV1,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionBehavior {
    PortableV1,
    StablePresetSystemPromptV1,
    XaiSessionV1,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TurnEndBehavior {
    PortableV1,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ConfigurationBehavior {
    PortableV1,
    AcpConfigOptionsV1,
    XaiSessionV1,
    AnthropicGatewayV1,
    OpenaiGatewayV1,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(untagged)]
pub enum LiteralValue {
    String(String),
    Bool(bool),
    Integer(i64),
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct RuntimeErrorRule {
    pub when: TextMatchExpression,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<String>,
    pub keep_worker_alive: bool,
    pub retry_once_without_visible_update: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "interface", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExecutionBehavior {
    JsonrpcV1 { executor_digests: BTreeSet<String> },
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextMatchExpression {
    Contains { value: String },
    All { values: Vec<TextMatchExpression> },
    Any { values: Vec<TextMatchExpression> },
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginKind {
    AgentProvider,
    AuthenticationProvider,
    CodeIntelligence,
    TelemetryBackend,
    WorkspaceExtension,
    MemoryBackend,
    CallProfile,
    McpServer,
    MachineBrowser,
    ReviewExtension,
    EvalMetricPack,
}

impl PluginKind {
    /// What a person may install on a Machine from a release pinned by the host.
    #[must_use]
    pub fn managed(&self) -> bool {
        matches!(self, Self::WorkspaceExtension | Self::MachineBrowser)
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PluginContractInventory {
    pub plugin_sdk_version: String,
    pub min_manifest_schema: u16,
    pub max_manifest_schema: u16,
    pub min_package_schema: u16,
    pub max_package_schema: u16,
    pub min_release_schema: u16,
    pub max_release_schema: u16,
    pub min_agent_provider_schema: u16,
    pub max_agent_provider_schema: u16,
    pub min_authentication_provider_schema: u16,
    pub max_authentication_provider_schema: u16,
    pub min_code_intelligence_schema: u16,
    pub max_code_intelligence_schema: u16,
    pub min_host_bundle_schema: u16,
    pub max_host_bundle_schema: u16,
    pub min_host_schema: u16,
    pub max_host_schema: u16,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PluginRelease {
    pub release_schema: u16,
    pub plugin_id: String,
    pub plugin_version: String,
    pub plugin_kind: PluginKind,
    pub package_digest: String,
    pub artifact_digest: String,
    pub artifact_url: String,
    pub publisher: String,
    pub contract_fingerprint: String,
    pub component_release: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_bundle_digest: Option<String>,
    pub signature: String,
    pub supported_platforms: Vec<PlatformTarget>,
    pub runtime_artifacts: Vec<PluginRuntimeArtifacts>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PluginRuntimeArtifacts {
    pub os: OperatingSystem,
    pub architecture: Architecture,
    pub components: Vec<ReleasedPluginComponent>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct ReleasedPluginComponent {
    pub kind: PluginComponentKind,
    pub slot: String,
    pub dependency: String,
    pub version: String,
    pub command: String,
    pub artifact_url: String,
    pub artifact_digest: String,
    pub artifact_format: PluginArtifactFormat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<String>,
    pub probe: PluginArtifactProbe,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginComponentKind {
    AgentCli,
    AgentAdapter,
    AgentGateway,
    AcpRuntime,
    CodeIntelligenceAdapter,
    CodeIntelligenceServer,
    McpServer,
    MachineBrowserRuntime,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginArtifactFormat {
    Raw,
    TarGz,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PluginArtifactProbe {
    pub args: Vec<String>,
    pub timeout_ms: u64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginInstallationState {
    Missing,
    Installing,
    Active,
    Uninstalling,
    Incompatible,
    Failed,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PluginInventory {
    pub plugin_id: String,
    pub plugin_version: String,
    pub plugin_kind: PluginKind,
    pub generation_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installation_revision: Option<InstallationRevision>,
    pub contract_fingerprint: String,
    pub state: PluginInstallationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_generation_digest: Option<String>,
    pub active_session_leases: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_generation: Option<u64>,
    pub replica_state: ProviderReplicaState,
    pub materialization_state: ProviderMaterializationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderReplicaState {
    Absent,
    Pending,
    Storing,
    Current,
    Failed,
    Revoking,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderMaterializationState {
    NotInstalled,
    Applying,
    Current,
    Failed,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesiredPlugin {
    pub release: PluginRelease,
    pub package_base64: String,
    pub publisher_public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_bundle_base64: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct InstallationRevision(String);

impl TryFrom<String> for InstallationRevision {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.strip_prefix("installation-").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }) {
            Ok(Self(value))
        } else {
            Err("invalid installation revision")
        }
    }
}

impl From<InstallationRevision> for String {
    fn from(value: InstallationRevision) -> Self {
        value.0
    }
}
#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallTarget {
    Vacant {},
    Installed {
        revision: InstallationRevision,
        generation_digest: String,
    },
    Removed {
        revision: InstallationRevision,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct InstallTargetQuery {
    pub schema: u16,
    pub service_id: String,
    pub machine_id: String,
    pub plugin_id: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct InstallStep {
    pub schema: u16,
    pub operation_id: String,
    pub service_id: String,
    pub machine_id: String,
    pub plan_digest: String,
    pub plugin_id: String,
    pub plugin_kind: PluginKind,
    pub plugin_version: String,
    pub generation_digest: String,
    pub contract_fingerprint: String,
    pub envelope_digest: String,
    pub expected: InstallTarget,
    pub expires_at_ms: i64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallPhase {
    Prepared,
    Staging,
    Activating,
    ProjectingAuthentication,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallRejection {
    Expired,
    AuthorizationEnded,
    TargetChanged,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallUncertainty {
    Interrupted,
    EffectFailure,
    AuthorizationEnded,
    Expired,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallOutcome {
    Pending {
        phase: InstallPhase,
    },
    Applied {
        revision: InstallationRevision,
    },
    Rejected {
        reason: InstallRejection,
    },
    Unknown {
        phase: InstallPhase,
        reason: InstallUncertainty,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct InstallReceipt {
    pub step: InstallStep,
    pub request_digest: String,
    pub outcome: InstallOutcome,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallUnavailable {
    ReaderOnly,
    WrongOwner,
    InvalidRequest,
    IdentityConflict,
    SlotFenced,
    TargetChanged,
    Untracked,
    Capacity,
    Storage,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallLookup {
    NotFound {},
    Found { receipt: Box<InstallReceipt> },
    Unavailable { reason: InstallUnavailable },
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct InstallObservation {
    pub admission_enabled: bool,
    pub result: InstallLookup,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallTargetObservation {
    Observed {
        query_digest: String,
        admission_enabled: bool,
        target: InstallTarget,
    },
    Unavailable {
        reason: InstallUnavailable,
    },
}
