//! Declarative experiment specs, closed-vocabulary telemetry types,
//! deterministic cohort bucketing, and durable record types for Cowboy
//! session-level A/B experimentation.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// Current declarative experiment spec schema version.
pub const EXPERIMENT_SPEC_SCHEMA: u32 = 1;
/// Basis points summing to 100%.
pub const WEIGHT_BPS_TOTAL: u32 = 10_000;
/// Maximum arms allowed in one experiment.
pub const MAX_ARMS_PER_EXPERIMENT: usize = 8;
/// Default rolling guardrail window in minutes.
pub const DEFAULT_ROLLING_WINDOW_MINUTES: u32 = 60;
/// Default minimum distinct sessions per arm in rolling guardrail window.
pub const DEFAULT_GUARDRAIL_MIN_SESSIONS: u32 = 5;
/// Default minimum calls per arm in rolling guardrail window.
pub const DEFAULT_GUARDRAIL_MIN_CALLS: u32 = 30;
/// Default absolute latency delta floor (ms) before p95 latency tripwire fires.
pub const DEFAULT_MIN_P95_LATENCY_ABS_DELTA_MS: u64 = 1_500;
/// Default consecutive failing guardrail windows before pausing.
pub const DEFAULT_PERSISTENCE_WINDOWS: u32 = 2;

/// Hard operator-owned policy floors from `cowboy-service.toml` `[experiments]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExperimentPolicyFloors {
    pub enabled: bool,
    pub max_active_experiments: usize,
    pub hard_min_sessions_per_arm: u32,
    pub hard_min_days: u32,
    pub hard_srm_alpha: f64,
}

impl Default for ExperimentPolicyFloors {
    fn default() -> Self {
        Self {
            enabled: true,
            max_active_experiments: 8,
            hard_min_sessions_per_arm: 20,
            hard_min_days: 3,
            hard_srm_alpha: 0.001,
        }
    }
}

/// Mutually exclusive capability layers. At most one running experiment per
/// `(owner_user_id, layer)` and one effective assignment per `(session incarnation, layer)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentLayer {
    CowboyMcp,
    MatrixMcp,
    Prompt,
    CachePolicy,
    McpPlugin,
}

impl ExperimentLayer {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CowboyMcp => "cowboy_mcp",
            Self::MatrixMcp => "matrix_mcp",
            Self::Prompt => "prompt",
            Self::CachePolicy => "cache_policy",
            Self::McpPlugin => "mcp_plugin",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "cowboy_mcp" => Ok(Self::CowboyMcp),
            "matrix_mcp" => Ok(Self::MatrixMcp),
            "prompt" => Ok(Self::Prompt),
            "cache_policy" => Ok(Self::CachePolicy),
            "mcp_plugin" => Ok(Self::McpPlugin),
            _ => anyhow::bail!("invalid experiment layer: {raw}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentState {
    Draft,
    Running,
    Paused,
    HaltedSafety,
    Concluded,
    Archived,
}

impl ExperimentState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::HaltedSafety => "halted_safety",
            Self::Concluded => "concluded",
            Self::Archived => "archived",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "draft" => Ok(Self::Draft),
            "running" => Ok(Self::Running),
            "paused" => Ok(Self::Paused),
            "halted_safety" => Ok(Self::HaltedSafety),
            "concluded" => Ok(Self::Concluded),
            "archived" => Ok(Self::Archived),
            _ => anyhow::bail!("invalid experiment state: {raw}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllocationMode {
    #[default]
    Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForkPolicy {
    #[default]
    BaselineUnassigned,
    InheritNonRandomized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContinuationPolicy {
    #[default]
    BaselineUnassigned,
    FreshEnroll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimaryDirection {
    #[default]
    LowerIsBetter,
    HigherIsBetter,
}

impl PrimaryDirection {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LowerIsBetter => "lower_is_better",
            Self::HigherIsBetter => "higher_is_better",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitoringMode {
    #[default]
    FixedHorizon,
    SequentialAv,
}

impl MonitoringMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FixedHorizon => "fixed_horizon",
            Self::SequentialAv => "sequential_av",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArmRole {
    Control,
    Treatment,
}

impl ArmRole {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Treatment => "treatment",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetingSpec {
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub provider_accounts: Vec<String>,
    #[serde(default)]
    pub machines: Vec<String>,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub folder_ids: Vec<String>,
    #[serde(default)]
    pub origins: Vec<String>,
    #[serde(default = "default_true")]
    pub exclude_system_sessions: bool,
    #[serde(default)]
    pub fork_policy: ForkPolicy,
    #[serde(default)]
    pub continuation_policy: ContinuationPolicy,
}

impl Default for TargetingSpec {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            models: Vec::new(),
            provider_accounts: Vec::new(),
            machines: Vec::new(),
            workspace_ids: Vec::new(),
            folder_ids: Vec::new(),
            origins: Vec::new(),
            exclude_system_sessions: true,
            fork_policy: ForkPolicy::BaselineUnassigned,
            continuation_policy: ContinuationPolicy::BaselineUnassigned,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedCell {
    pub provider: String,
    #[serde(default = "default_wildcard")]
    pub model: String,
}

fn default_true() -> bool {
    true
}

fn default_wildcard() -> String {
    "*".to_owned()
}

fn default_min_relative_gain() -> f64 {
    0.10
}

fn default_horizon_days() -> u32 {
    7
}

fn default_min_sessions_per_arm() -> u32 {
    25
}

fn default_min_sessions_per_cell_arm() -> u32 {
    10
}

fn default_non_inferiority_margin() -> f64 {
    0.05
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreregistrationSpec {
    pub primary_metric: String,
    #[serde(default)]
    pub primary_direction: PrimaryDirection,
    #[serde(default = "default_min_relative_gain")]
    pub min_relative_gain: f64,
    #[serde(default)]
    pub planned_cells: Vec<PlannedCell>,
    #[serde(default = "default_horizon_days")]
    pub horizon_days: u32,
    #[serde(default = "default_min_sessions_per_arm")]
    pub min_sessions_per_arm: u32,
    #[serde(default = "default_min_sessions_per_cell_arm")]
    pub min_sessions_per_cell_arm: u32,
    #[serde(default = "default_non_inferiority_margin")]
    pub non_inferiority_margin: f64,
    #[serde(default)]
    pub monitoring_mode: MonitoringMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatrixMcpOverride {
    pub surface_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attested_instance_id: Option<String>,
}

impl MatrixMcpOverride {
    /// Validate and map a Matrix surface identifier to its canonical HTTP path.
    pub fn mcp_path(&self) -> Result<&'static str> {
        matrix_surface_to_path(&self.surface_id)
    }
}

/// Canonical Matrix surface identifier to HTTP MCP path mapping.
pub fn matrix_surface_to_path(surface_id: &str) -> Result<&'static str> {
    match surface_id {
        "legacy_hybrid" | "direct_v2" => Ok("/mcp"),
        "direct_v1" => Ok("/mcp/direct"),
        "blitz_lean" => Ok("/mcp/blitz"),
        _ => anyhow::bail!("unsupported matrix_mcp surface_id: {surface_id}"),
    }
}

/// Allowed tool names for each Matrix surface.
#[must_use]
pub fn matrix_surface_allowed_tools(surface_id: &str) -> &'static [&'static str] {
    match surface_id {
        "blitz_lean" => &["memory_read", "memory_execute", "memory_receipt"],
        _ => &["memory_search", "memory_get", "memory_put", "memory_forget"],
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CowboyMcpOverride {
    pub profile: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub features: BTreeMap<String, bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_shim_version: Option<String>,
}

/// Valid Cowboy MCP profile identifiers.
#[must_use]
pub fn is_valid_cowboy_mcp_profile(profile: &str) -> bool {
    matches!(profile, "default" | "v1_current" | "v2_compact")
}

/// Deterministic catalog digest for a Cowboy MCP profile + feature flags.
/// Uses a typed struct so field order is independent of `serde_json/preserve_order`.
#[must_use]
pub fn cowboy_mcp_catalog_digest(profile: &str, features: &BTreeMap<String, bool>) -> String {
    #[derive(Serialize)]
    struct CatalogDigestPayload<'a> {
        schema: u8,
        profile: &'a str,
        features: &'a BTreeMap<String, bool>,
    }
    let payload = serde_json::to_string(&CatalogDigestPayload {
        schema: 1,
        profile,
        features,
    })
    .unwrap_or_default();
    format!("sha256:{}", sha256_hex(&payload))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptOverride {
    pub call_profile_id: String,
    pub guidance_digest: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachePolicyOverride {
    pub profile: String,
    #[serde(default)]
    pub shadow_only: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPluginOverride {
    pub plugin_id: String,
    pub attested_instance_id: String,
    pub surface_id: String,
}

/// Extensible typed override bag per experiment arm.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ArmOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cowboy_mcp: Option<CowboyMcpOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix_mcp: Option<MatrixMcpOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PromptOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_policy: Option<CachePolicyOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_plugin: Option<McpPluginOverride>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmSpec {
    pub id: String,
    pub role: ArmRole,
    pub weight_bps: u32,
    #[serde(default)]
    pub overrides: ArmOverrides,
}

fn default_rolling_window_minutes() -> u32 {
    DEFAULT_ROLLING_WINDOW_MINUTES
}

fn default_guardrail_min_sessions() -> u32 {
    DEFAULT_GUARDRAIL_MIN_SESSIONS
}

fn default_guardrail_min_calls() -> u32 {
    DEFAULT_GUARDRAIL_MIN_CALLS
}

fn default_max_discovery_failure_rate() -> f64 {
    0.02
}

fn default_max_error_rate_delta_pp() -> f64 {
    15.0
}

fn default_max_p95_latency_ratio() -> f64 {
    3.0
}

fn default_min_p95_latency_abs_delta_ms() -> u64 {
    DEFAULT_MIN_P95_LATENCY_ABS_DELTA_MS
}

fn default_persistence_windows() -> u32 {
    DEFAULT_PERSISTENCE_WINDOWS
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuardrailsSpec {
    #[serde(default = "default_rolling_window_minutes")]
    pub rolling_window_minutes: u32,
    #[serde(default = "default_guardrail_min_sessions")]
    pub min_distinct_sessions_per_arm: u32,
    #[serde(default = "default_guardrail_min_calls")]
    pub min_calls_per_arm: u32,
    #[serde(default = "default_max_discovery_failure_rate")]
    pub max_discovery_failure_rate: f64,
    #[serde(default = "default_max_error_rate_delta_pp")]
    pub max_error_rate_delta_pp: f64,
    #[serde(default = "default_max_p95_latency_ratio")]
    pub max_p95_latency_ratio: f64,
    #[serde(default = "default_min_p95_latency_abs_delta_ms")]
    pub min_p95_latency_abs_delta_ms: u64,
    #[serde(default = "default_persistence_windows")]
    pub persistence_windows: u32,
}

impl Default for GuardrailsSpec {
    fn default() -> Self {
        Self {
            rolling_window_minutes: DEFAULT_ROLLING_WINDOW_MINUTES,
            min_distinct_sessions_per_arm: DEFAULT_GUARDRAIL_MIN_SESSIONS,
            min_calls_per_arm: DEFAULT_GUARDRAIL_MIN_CALLS,
            max_discovery_failure_rate: 0.02,
            max_error_rate_delta_pp: 15.0,
            max_p95_latency_ratio: 3.0,
            min_p95_latency_abs_delta_ms: DEFAULT_MIN_P95_LATENCY_ABS_DELTA_MS,
            persistence_windows: DEFAULT_PERSISTENCE_WINDOWS,
        }
    }
}

/// Complete declarative experiment specification (JSON / TOML).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentSpec {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub layer: ExperimentLayer,
    pub seed: String,
    #[serde(default)]
    pub allocation_mode: AllocationMode,
    #[serde(default)]
    pub targeting: TargetingSpec,
    pub preregistration: PreregistrationSpec,
    pub arms: Vec<ArmSpec>,
    #[serde(default)]
    pub guardrails: GuardrailsSpec,
}

fn default_schema() -> u32 {
    EXPERIMENT_SPEC_SCHEMA
}

impl ExperimentSpec {
    /// Validate syntax, arm weights, layer override matching, and policy floors.
    #[allow(clippy::too_many_lines)]
    pub fn validate(&self, floors: ExperimentPolicyFloors) -> Result<()> {
        ensure!(
            self.schema == EXPERIMENT_SPEC_SCHEMA,
            "unsupported experiment spec schema: {}",
            self.schema
        );
        ensure!(
            valid_experiment_slug(&self.id, 3, 64),
            "experiment id must be 3-64 chars of [a-z0-9_-], starting with alphanumeric"
        );
        ensure!(
            !self.name.trim().is_empty() && self.name.len() <= 120,
            "experiment name must be 1-120 characters"
        );
        ensure!(
            self.description.len() <= 1024,
            "experiment description must be <= 1024 characters"
        );
        ensure!(
            !self.seed.trim().is_empty() && self.seed.len() <= 128,
            "experiment seed must be 1-128 non-empty characters"
        );
        ensure!(
            self.arms.len() >= 2 && self.arms.len() <= MAX_ARMS_PER_EXPERIMENT,
            "experiment must declare 2..={MAX_ARMS_PER_EXPERIMENT} arms"
        );
        let mut seen_arms = BTreeSet::new();
        let mut control_count = 0usize;
        let mut weight_sum: u32 = 0;
        for arm in &self.arms {
            ensure!(
                valid_experiment_slug(&arm.id, 1, 64),
                "invalid arm id: {}",
                arm.id
            );
            ensure!(
                seen_arms.insert(arm.id.as_str()),
                "duplicate arm id: {}",
                arm.id
            );
            ensure!(arm.weight_bps > 0, "arm {} weight_bps must be > 0", arm.id);
            weight_sum = weight_sum
                .checked_add(arm.weight_bps)
                .ok_or_else(|| anyhow::anyhow!("arm weights overflow"))?;
            if arm.role == ArmRole::Control {
                control_count += 1;
            }
            validate_arm_overrides(self.layer, &arm.id, &arm.overrides)?;
        }
        ensure!(
            control_count == 1,
            "experiment must have exactly one control arm, found {control_count}"
        );
        ensure!(
            weight_sum == WEIGHT_BPS_TOTAL,
            "arm weight_bps must sum to {WEIGHT_BPS_TOTAL}, got {weight_sum}"
        );

        // Preregistration invariants & hard operator floors.
        ensure!(
            !self.preregistration.primary_metric.trim().is_empty()
                && self.preregistration.primary_metric.len() <= 64,
            "preregistration.primary_metric must be 1-64 characters"
        );
        ensure!(
            self.preregistration.min_relative_gain.is_finite()
                && self.preregistration.min_relative_gain >= 0.0
                && self.preregistration.min_relative_gain <= 0.95,
            "preregistration.min_relative_gain must be in [0.0, 0.95]"
        );
        ensure!(
            self.preregistration.non_inferiority_margin.is_finite()
                && self.preregistration.non_inferiority_margin >= 0.0
                && self.preregistration.non_inferiority_margin <= 0.5,
            "preregistration.non_inferiority_margin must be in [0.0, 0.5]"
        );
        ensure!(
            self.preregistration.min_sessions_per_arm >= floors.hard_min_sessions_per_arm,
            "preregistration.min_sessions_per_arm ({}) cannot be lower than operator floor ({})",
            self.preregistration.min_sessions_per_arm,
            floors.hard_min_sessions_per_arm
        );
        ensure!(
            self.preregistration.horizon_days >= floors.hard_min_days,
            "preregistration.horizon_days ({}) cannot be lower than operator floor ({})",
            self.preregistration.horizon_days,
            floors.hard_min_days
        );
        ensure!(
            !self.preregistration.planned_cells.is_empty()
                && self.preregistration.planned_cells.len() <= 32,
            "preregistration.planned_cells must declare 1..=32 planned cells"
        );
        let mut cell_keys = BTreeSet::new();
        for cell in &self.preregistration.planned_cells {
            ensure!(
                !cell.provider.trim().is_empty() && !cell.model.trim().is_empty(),
                "planned_cells entries must specify non-empty provider and model"
            );
            let key = format!("{}::{}", cell.provider, cell.model);
            ensure!(
                cell_keys.insert(key.clone()),
                "duplicate planned cell: {key}"
            );
        }

        // Guardrail bounds.
        ensure!(
            (5..=1440).contains(&self.guardrails.rolling_window_minutes),
            "guardrails.rolling_window_minutes must be in 5..=1440"
        );
        ensure!(
            self.guardrails.min_distinct_sessions_per_arm >= 1,
            "guardrails.min_distinct_sessions_per_arm must be >= 1"
        );
        ensure!(
            self.guardrails.min_calls_per_arm >= 1,
            "guardrails.min_calls_per_arm must be >= 1"
        );
        ensure!(
            (1..=10).contains(&self.guardrails.persistence_windows),
            "guardrails.persistence_windows must be in 1..=10"
        );
        Ok(())
    }

    /// Canonical serialized JSON string and its SHA-256 hex digest.
    pub fn canonical_json_and_sha256(&self) -> Result<(String, String)> {
        let value = serde_json::to_value(self)?;
        let canonical = canonical_json_string(&value);
        let digest = sha256_hex(&canonical);
        Ok((canonical, digest))
    }

    /// Return the single control arm.
    #[must_use]
    pub fn control_arm(&self) -> Option<&ArmSpec> {
        self.arms.iter().find(|arm| arm.role == ArmRole::Control)
    }

    /// Return the first treatment arm (used for primary two-arm contrast).
    #[must_use]
    pub fn primary_treatment_arm(&self) -> Option<&ArmSpec> {
        self.arms.iter().find(|arm| arm.role == ArmRole::Treatment)
    }

    /// Select arm deterministically for a `0..10_000` bucket.
    #[must_use]
    pub fn arm_for_bucket(&self, bucket: u32) -> Option<&ArmSpec> {
        let mut cursor = 0u32;
        for arm in &self.arms {
            cursor = cursor.saturating_add(arm.weight_bps);
            if bucket < cursor {
                return Some(arm);
            }
        }
        self.arms.last()
    }

    /// Required readiness capability keys across ALL arms (checked before hashing!).
    #[must_use]
    pub fn required_capability_keys(&self) -> Vec<String> {
        let mut keys = BTreeSet::new();
        for arm in &self.arms {
            keys.insert(arm_capability_key(self.layer, &arm.overrides));
        }
        keys.into_iter().collect()
    }
}

fn validate_arm_overrides(layer: ExperimentLayer, arm_id: &str, ov: &ArmOverrides) -> Result<()> {
    match layer {
        ExperimentLayer::CowboyMcp => {
            let cfg = ov
                .cowboy_mcp
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("arm {arm_id} missing overrides.cowboy_mcp"))?;
            ensure!(
                is_valid_cowboy_mcp_profile(&cfg.profile),
                "arm {arm_id} unsupported cowboy_mcp profile: {}",
                cfg.profile
            );
            ensure!(
                ov.matrix_mcp.is_none()
                    && ov.prompt.is_none()
                    && ov.cache_policy.is_none()
                    && ov.mcp_plugin.is_none(),
                "arm {arm_id} overrides must only target layer cowboy_mcp"
            );
        }
        ExperimentLayer::MatrixMcp => {
            let cfg = ov
                .matrix_mcp
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("arm {arm_id} missing overrides.matrix_mcp"))?;
            let _ = cfg.mcp_path()?;
            ensure!(
                ov.cowboy_mcp.is_none()
                    && ov.prompt.is_none()
                    && ov.cache_policy.is_none()
                    && ov.mcp_plugin.is_none(),
                "arm {arm_id} overrides must only target layer matrix_mcp"
            );
        }
        ExperimentLayer::Prompt => {
            let cfg = ov
                .prompt
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("arm {arm_id} missing overrides.prompt"))?;
            ensure!(
                !cfg.call_profile_id.trim().is_empty() && !cfg.guidance_digest.trim().is_empty(),
                "arm {arm_id} prompt override requires call_profile_id and guidance_digest"
            );
        }
        ExperimentLayer::CachePolicy => {
            let cfg = ov
                .cache_policy
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("arm {arm_id} missing overrides.cache_policy"))?;
            ensure!(
                !cfg.profile.trim().is_empty(),
                "arm {arm_id} cache_policy override requires profile"
            );
        }
        ExperimentLayer::McpPlugin => {
            let cfg = ov
                .mcp_plugin
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("arm {arm_id} missing overrides.mcp_plugin"))?;
            ensure!(
                !cfg.plugin_id.trim().is_empty()
                    && !cfg.attested_instance_id.trim().is_empty()
                    && !cfg.surface_id.trim().is_empty(),
                "arm {arm_id} mcp_plugin override requires plugin_id, attested_instance_id, surface_id"
            );
        }
    }
    Ok(())
}

/// Stable readiness lookup key for one arm override.
#[must_use]
pub fn arm_capability_key(layer: ExperimentLayer, ov: &ArmOverrides) -> String {
    match layer {
        ExperimentLayer::CowboyMcp => {
            let profile = ov
                .cowboy_mcp
                .as_ref()
                .map_or("v1_current", |c| c.profile.as_str());
            format!("cowboy_mcp:{profile}")
        }
        ExperimentLayer::MatrixMcp => {
            let surface = ov
                .matrix_mcp
                .as_ref()
                .map_or("legacy_hybrid", |m| m.surface_id.as_str());
            if let Some(inst) = ov
                .matrix_mcp
                .as_ref()
                .and_then(|m| m.attested_instance_id.as_deref())
            {
                format!("matrix_mcp:{inst}:{surface}")
            } else {
                format!("matrix_mcp:{surface}")
            }
        }
        ExperimentLayer::Prompt => {
            let id = ov
                .prompt
                .as_ref()
                .map_or("default", |p| p.call_profile_id.as_str());
            format!("prompt:{id}")
        }
        ExperimentLayer::CachePolicy => {
            let p = ov
                .cache_policy
                .as_ref()
                .map_or("default", |c| c.profile.as_str());
            format!("cache_policy:{p}")
        }
        ExperimentLayer::McpPlugin => {
            if let Some(p) = ov.mcp_plugin.as_ref() {
                format!(
                    "mcp_plugin:{}:{}:{}",
                    p.plugin_id, p.attested_instance_id, p.surface_id
                )
            } else {
                "mcp_plugin:unknown".to_owned()
            }
        }
    }
}

/// Build the frozen `resolved_target_json` persisted with an assignment row.
#[must_use]
pub fn resolved_target_for_arm(
    layer: ExperimentLayer,
    arm: &ArmSpec,
    readiness: Option<&EndpointReadiness>,
) -> Value {
    match layer {
        ExperimentLayer::CowboyMcp => {
            let cfg = arm.overrides.cowboy_mcp.as_ref();
            let profile = cfg.map_or("v1_current", |c| c.profile.as_str());
            let empty = BTreeMap::new();
            let features = cfg.map_or(&empty, |c| &c.features);
            let digest = cowboy_mcp_catalog_digest(profile, features);
            json!({
                "layer": "cowboy_mcp",
                "cowboy_mcp_profile": profile,
                "features": features,
                "catalog_digest": digest,
                "min_shim_version": cfg.and_then(|c| c.min_shim_version.as_deref()).unwrap_or("0.1.0"),
            })
        }
        ExperimentLayer::MatrixMcp => {
            let cfg = arm.overrides.matrix_mcp.as_ref();
            let surface_id = cfg.map_or("legacy_hybrid", |m| m.surface_id.as_str());
            let mcp_path = matrix_surface_to_path(surface_id).unwrap_or("/mcp");
            let allowed_tools = matrix_surface_allowed_tools(surface_id);
            json!({
                "layer": "matrix_mcp",
                "surface_id": surface_id,
                "mcp_path": mcp_path,
                "allowed_tools": allowed_tools,
                "attested_instance_id": cfg
                    .and_then(|m| m.attested_instance_id.as_deref())
                    .or_else(|| readiness.and_then(|r| r.attested_instance_id.as_deref())),
                "serving_version_digest": readiness.and_then(|r| r.serving_version_digest.as_deref()),
            })
        }
        ExperimentLayer::Prompt => json!({
            "layer": "prompt",
            "override": arm.overrides.prompt,
        }),
        ExperimentLayer::CachePolicy => json!({
            "layer": "cache_policy",
            "override": arm.overrides.cache_policy,
        }),
        ExperimentLayer::McpPlugin => json!({
            "layer": "mcp_plugin",
            "override": arm.overrides.mcp_plugin,
            "serving_version_digest": readiness.and_then(|r| r.serving_version_digest.as_deref()),
        }),
    }
}

/// Deterministic fixed-cohort hash bucket in `0..10_000`.
#[must_use]
pub fn deterministic_bucket(
    experiment_id: &str,
    revision: i64,
    seed: &str,
    session_id: &str,
    session_created_at_ms: i64,
) -> u32 {
    let input = format!("{experiment_id}:{revision}:{seed}:{session_id}:{session_created_at_ms}");
    let digest = Sha256::digest(input.as_bytes());
    let mut prefix = [0u8; 8];
    prefix.copy_from_slice(&digest[..8]);
    let raw = u64::from_be_bytes(prefix) % u64::from(WEIGHT_BPS_TOTAL);
    u32::try_from(raw).unwrap_or(0)
}

#[must_use]
pub fn valid_experiment_slug(value: &str, min_len: usize, max_len: usize) -> bool {
    if value.len() < min_len || value.len() > max_len {
        return false;
    }
    let bytes = value.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}

#[must_use]
pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Deterministic salted non-identifying hash for `experiment_decision_snapshots.owner_user_hash`.
#[must_use]
pub fn salted_owner_hash(owner_user_id: &str, experiment_id: &str) -> String {
    sha256_hex(&format!(
        "cowboy-exp-owner-v1:{experiment_id}:{owner_user_id}"
    ))
}

fn canonical_json_string(value: &Value) -> String {
    fn write_canon(v: &Value, out: &mut String) {
        match v {
            Value::Object(map) => {
                out.push('{');
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push(':');
                    if let Some(child) = map.get(*k) {
                        write_canon(child, out);
                    }
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_canon(item, out);
                }
                out.push(']');
            }
            _ => out.push_str(&serde_json::to_string(v).unwrap_or_default()),
        }
    }
    let mut out = String::new();
    write_canon(value, &mut out);
    out
}

// ---------------------------------------------------------------------------
// Enrollment context & readiness gate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointReadiness {
    pub ready: bool,
    pub reason: Option<String>,
    pub attested_instance_id: Option<String>,
    pub serving_version_digest: Option<String>,
}

impl EndpointReadiness {
    #[must_use]
    pub fn ready() -> Self {
        Self {
            ready: true,
            reason: None,
            attested_instance_id: None,
            serving_version_digest: None,
        }
    }

    #[must_use]
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            ready: false,
            reason: Some(reason.into()),
            attested_instance_id: None,
            serving_version_digest: None,
        }
    }
}

/// Creation-time debug pin request (never allowed post-hoc on existing sessions).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugPinRequest {
    pub experiment_id: String,
    pub arm_id: String,
}

/// Live readiness, grants, and lineage context passed into durable session creation.
#[derive(Debug, Clone, Default)]
pub struct SessionEnrollmentInput {
    pub enabled: bool,
    pub model: Option<String>,
    pub folder_id: Option<String>,
    pub execution_machine_id: Option<String>,
    pub memory_home_machine_id: Option<String>,
    pub endpoint_readiness: BTreeMap<String, EndpointReadiness>,
    /// Whether the session's runtime Machine speaks `>= EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION`.
    /// `None` leaves delivery protocol checking to `endpoint_readiness` (unit tests).
    pub runtime_supports_experiment_extensions: Option<bool>,
    /// Whether the session's execution target supports delivering non-baseline
    /// `cowboy_mcp` profiles (e.g., `Some(false)` for Antigravity / execution-bound
    /// sessions whose target keeper spawns `cowboy mcp` without experiment overrides).
    pub execution_target_mcp_profile_supported: Option<bool>,
    /// Whether the exact serving `cowboy mcp` CLI binary on the target Machine
    /// has been verified to support non-baseline `cowboy_mcp` profiles.
    pub cowboy_mcp_shim_verified: Option<bool>,
    /// Verified semver version of the serving `cowboy mcp` CLI shim when attested.
    pub serving_shim_version: Option<String>,
    pub debug_pin: Option<DebugPinRequest>,
    pub parent_assignments: Vec<SessionExperimentAssignmentRecord>,
}

/// Atomic admission outcome for a live session request on one experiment layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionExperimentAdmission {
    /// No active or fenced arm assignment exists for this session on the layer.
    Unassigned,
    /// At least one assigned experiment or row for this session on the layer is safety-fenced.
    Fenced,
    /// One unfenced assigned arm is active for this session on the layer.
    Active(SessionExperimentAssignmentRecord),
}

/// Whether enrolling a session into `arm` on `layer` requires delivering
/// `SessionExtensions::experiment` to a protocol-62+ runtime Machine.
#[must_use]
pub fn arm_requires_machine_delivery(layer: ExperimentLayer, arm: &ArmSpec) -> bool {
    match layer {
        ExperimentLayer::CowboyMcp => {
            let Some(cfg) = arm.overrides.cowboy_mcp.as_ref() else {
                return false;
            };
            !matches!(cfg.profile.as_str(), "default" | "v1_current")
                || !cfg.features.is_empty()
                || cfg.min_shim_version.as_deref().is_some_and(
                    matrix_wire::experiment_wire::is_stricter_than_baseline_shim_version,
                )
        }
        ExperimentLayer::MatrixMcp => arm
            .overrides
            .matrix_mcp
            .as_ref()
            .is_some_and(|cfg| cfg.surface_id != "legacy_hybrid"),
        ExperimentLayer::Prompt | ExperimentLayer::CachePolicy | ExperimentLayer::McpPlugin => true,
    }
}

impl SessionEnrollmentInput {
    /// Check whether a specific arm's wire delivery and shim version floors are
    /// satisfied by this session's runtime context before hashing or pinning.
    pub fn check_arm_delivery_compatibility(
        &self,
        layer: ExperimentLayer,
        arm: &ArmSpec,
    ) -> Result<(), &'static str> {
        let requires_delivery = arm_requires_machine_delivery(layer, arm);
        if requires_delivery && self.runtime_supports_experiment_extensions == Some(false) {
            return Err("machine_protocol_upgrade_required");
        }
        if layer == ExperimentLayer::CowboyMcp && requires_delivery {
            if self.execution_target_mcp_profile_supported == Some(false) {
                return Err("execution_target_mcp_profile_unsupported");
            }
            if self.cowboy_mcp_shim_verified == Some(false) {
                return Err("cowboy_mcp_shim_capability_unverified");
            }
        }
        if layer == ExperimentLayer::CowboyMcp
            && let Some(min_ver) = arm
                .overrides
                .cowboy_mcp
                .as_ref()
                .and_then(|cfg| cfg.min_shim_version.as_deref())
        {
            let stricter_than_default =
                matrix_wire::experiment_wire::is_stricter_than_baseline_shim_version(min_ver);
            let Some(serving) = self.serving_shim_version.as_deref() else {
                if stricter_than_default {
                    return Err("shim_version_unverified");
                }
                return Ok(());
            };
            let Ok(required) = semver::Version::parse(min_ver) else {
                return Err("shim_version_upgrade_required");
            };
            let Ok(current) = semver::Version::parse(serving) else {
                return Err("shim_version_upgrade_required");
            };
            if current < required {
                return Err("shim_version_upgrade_required");
            }
        }
        Ok(())
    }

    /// Verify both delivery compatibility and endpoint readiness for a single arm.
    pub fn check_arm_readiness(&self, layer: ExperimentLayer, arm: &ArmSpec) -> Result<(), String> {
        self.check_arm_delivery_compatibility(layer, arm)
            .map_err(str::to_owned)?;
        let cap_key = arm_capability_key(layer, &arm.overrides);
        match self.endpoint_readiness.get(&cap_key) {
            Some(r) if r.ready => Ok(()),
            Some(r) => Err(r
                .reason
                .clone()
                .unwrap_or_else(|| "stale_or_missing_readiness".to_owned())),
            None => Err("stale_or_missing_readiness".to_owned()),
        }
    }

    /// Verify delivery compatibility and endpoint readiness across all arms before hashing.
    pub fn check_spec_readiness(
        &self,
        layer: ExperimentLayer,
        spec: &ExperimentSpec,
    ) -> Result<(), String> {
        for arm in &spec.arms {
            self.check_arm_readiness(layer, arm)?;
        }
        Ok(())
    }
    /// Evaluate whether `meta` satisfies targeting rules of `spec`.
    #[allow(clippy::too_many_arguments)]
    pub fn matches_targeting(
        &self,
        spec: &ExperimentSpec,
        provider: &str,
        provider_account_id: &str,
        machine_id: &str,
        workspace_id: Option<&str>,
        origin: &str,
        system: bool,
    ) -> Result<(), &'static str> {
        if system && spec.targeting.exclude_system_sessions {
            return Err("system_session_excluded");
        }
        if !spec.targeting.providers.is_empty()
            && !spec.targeting.providers.iter().any(|p| p == provider)
        {
            return Err("provider_not_targeted");
        }
        if !spec.targeting.models.is_empty() {
            let Some(model) = self.model.as_deref() else {
                return Err("model_not_targeted");
            };
            if !spec.targeting.models.iter().any(|m| m == "*" || m == model) {
                return Err("model_not_targeted");
            }
        }
        if !spec.targeting.provider_accounts.is_empty()
            && !spec
                .targeting
                .provider_accounts
                .iter()
                .any(|a| a == provider_account_id)
        {
            return Err("provider_account_not_targeted");
        }
        if !spec.targeting.machines.is_empty()
            && !spec.targeting.machines.iter().any(|m| m == machine_id)
        {
            return Err("machine_not_targeted");
        }
        if !spec.targeting.workspace_ids.is_empty() {
            let Some(ws) = workspace_id else {
                return Err("workspace_not_targeted");
            };
            if !spec.targeting.workspace_ids.iter().any(|w| w == ws) {
                return Err("workspace_not_targeted");
            }
        }
        if !spec.targeting.folder_ids.is_empty() {
            let Some(folder) = self.folder_id.as_deref() else {
                return Err("folder_not_targeted");
            };
            if !spec.targeting.folder_ids.iter().any(|f| f == folder) {
                return Err("folder_not_targeted");
            }
        }
        if !spec.targeting.origins.is_empty() && !spec.targeting.origins.iter().any(|o| o == origin)
        {
            return Err("origin_not_targeted");
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Closed-vocabulary MCP call telemetry types (re-exported from telemetry_types)
// ---------------------------------------------------------------------------

pub use super::telemetry_types::{
    ExperimentMcpCallFact, McpCallMode, McpCallStatus, McpDiscoverySource, McpProducerKind,
    McpSafetyFlag, McpServerKind, inner_call_bucket, normalize_error_code, normalize_help_topic,
    normalize_inner_op, normalize_model_bucket, normalize_provider_bucket, normalize_tool_name,
};

// ---------------------------------------------------------------------------
// Durable database record types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentRecord {
    pub id: String,
    pub owner_user_id: String,
    pub name: String,
    pub description: String,
    pub layer: ExperimentLayer,
    pub state: ExperimentState,
    pub revision: i64,
    pub spec_sha256: String,
    pub spec_json: String,
    pub safety_fenced: bool,
    pub fenced_capability_json: Option<String>,
    pub winner_arm: Option<String>,
    pub halt_reason: Option<String>,
    pub created_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub updated_at_ms: i64,
    pub concluded_at_ms: Option<i64>,
}

impl ExperimentRecord {
    pub fn parsed_spec(&self) -> Result<ExperimentSpec> {
        Ok(serde_json::from_str(&self.spec_json)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentRevisionRecord {
    pub experiment_id: String,
    pub revision: i64,
    pub spec_sha256: String,
    pub spec_json: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalAction {
    Start,
    Resume,
    SetWeights,
    Conclude,
    ClearSafetyFence,
}

impl ProposalAction {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Resume => "resume",
            Self::SetWeights => "set_weights",
            Self::Conclude => "conclude",
            Self::ClearSafetyFence => "clear_safety_fence",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "start" => Ok(Self::Start),
            "resume" => Ok(Self::Resume),
            "set_weights" => Ok(Self::SetWeights),
            "conclude" => Ok(Self::Conclude),
            "clear_safety_fence" => Ok(Self::ClearSafetyFence),
            _ => anyhow::bail!("invalid transition action: {raw}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    Pending,
    Approved,
    Rejected,
    Expired,
    Committed,
}

impl ProposalState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Expired => "expired",
            Self::Committed => "committed",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "pending" => Ok(Self::Pending),
            "approved" => Ok(Self::Approved),
            "rejected" => Ok(Self::Rejected),
            "expired" => Ok(Self::Expired),
            "committed" => Ok(Self::Committed),
            _ => anyhow::bail!("invalid proposal state: {raw}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentActorKind {
    HumanUi,
    AgentMcp,
    AutoGuardrail,
    Cli,
}

impl ExperimentActorKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HumanUi => "human_ui",
            Self::AgentMcp => "agent_mcp",
            Self::AutoGuardrail => "auto_guardrail",
            Self::Cli => "cli",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentProposalRecord {
    pub proposal_id: String,
    pub experiment_id: String,
    pub owner_user_id: String,
    pub expected_revision: i64,
    pub spec_sha256: String,
    pub transition_action: ProposalAction,
    pub payload_json: String,
    pub proposer_kind: String,
    pub proposer_session_id: Option<String>,
    pub origin_principal_json: String,
    pub state: ProposalState,
    pub approver_kind: Option<String>,
    pub operation_id: Option<String>,
    pub receipt_json: Option<String>,
    pub created_at_ms: i64,
    pub resolved_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentSource {
    Randomized,
    DebugPin,
    Ineligible,
    ForkInherited,
}

impl AssignmentSource {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Randomized => "randomized",
            Self::DebugPin => "debug_pin",
            Self::Ineligible => "ineligible",
            Self::ForkInherited => "fork_inherited",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "randomized" => Ok(Self::Randomized),
            "debug_pin" => Ok(Self::DebugPin),
            "ineligible" => Ok(Self::Ineligible),
            "fork_inherited" => Ok(Self::ForkInherited),
            _ => anyhow::bail!("invalid assignment_source: {raw}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExposureState {
    AssignedPending,
    Exposed,
    AssignedUnexposed,
    Fenced,
}

impl ExposureState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AssignedPending => "assigned_pending",
            Self::Exposed => "exposed",
            Self::AssignedUnexposed => "assigned_unexposed",
            Self::Fenced => "fenced",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "assigned_pending" => Ok(Self::AssignedPending),
            "exposed" => Ok(Self::Exposed),
            "assigned_unexposed" => Ok(Self::AssignedUnexposed),
            "fenced" => Ok(Self::Fenced),
            _ => anyhow::bail!("invalid exposure_state: {raw}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionExperimentAssignmentRecord {
    #[serde(
        default = "legacy_assignment_agent",
        skip_serializing_if = "is_legacy_assignment_agent"
    )]
    pub agent_no: i32,
    pub session_id: String,
    pub session_created_at_ms: i64,
    pub experiment_id: String,
    pub experiment_revision: i64,
    pub layer: ExperimentLayer,
    pub arm_id: Option<String>,
    pub assignment_prob_bps: Option<i64>,
    pub assignment_source: AssignmentSource,
    pub exposure_state: ExposureState,
    pub ineligible_reason: Option<String>,
    pub resolved_target_json: String,
    pub assigned_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentDecisionSnapshotRecord {
    pub snapshot_id: String,
    pub experiment_id: String,
    pub owner_user_hash: String,
    pub experiment_revision: i64,
    pub analysis_version: String,
    pub cutoff_ms: i64,
    pub cohort_counts_json: String,
    pub missingness_json: String,
    pub srm_json: String,
    pub stats_json: String,
    pub verdict: String,
    pub reasons_json: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentAuditRecord {
    pub id: i64,
    pub experiment_id: String,
    pub actor_kind: String,
    pub actor_session_id: Option<String>,
    pub origin_principal_json: String,
    pub operation_id: Option<String>,
    pub before_revision: Option<i64>,
    pub after_revision: i64,
    pub action: String,
    pub change_summary_json: String,
    pub reason: String,
    pub ts_ms: i64,
}

/// Batch ingestion health result.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactBatchIngestResult {
    pub inserted: u64,
    pub duplicates_ignored: u64,
}

fn legacy_assignment_agent() -> i32 {
    1
}
#[allow(clippy::trivially_copy_pass_by_ref)] // Serde skip_serializing_if passes a reference.
fn is_legacy_assignment_agent(agent: &i32) -> bool {
    *agent == 1
}
