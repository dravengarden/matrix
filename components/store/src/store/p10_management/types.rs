//! Types and fail-closed validators for the P10-C management plane
//! (`p10_account_grants`, `p10_management_profiles`, `p10_profile_bindings`,
//! and owner budget/admission metrics).

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Portolan B management profile kinds stored in `p10_management_profiles`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum P10ProfileKind {
    PlacementProfile,
    CallPolicy,
    EnvironmentProfile,
    /// What one project asks of its execution environment.
    ProjectEnvironment,
}

impl P10ProfileKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PlacementProfile => "placement_profile",
            Self::CallPolicy => "call_policy",
            Self::EnvironmentProfile => "environment_profile",
            Self::ProjectEnvironment => "project_environment",
        }
    }

    pub const fn portolan_kind(self) -> &'static str {
        match self {
            Self::PlacementProfile => "placement-profiles",
            Self::CallPolicy => "call-policies",
            Self::EnvironmentProfile => "environment-profiles",
            Self::ProjectEnvironment => "project-environments",
        }
    }

    pub const fn portolan_filename(self) -> &'static str {
        match self {
            Self::PlacementProfile => "placement-profile.json",
            Self::CallPolicy => "call-policy.json",
            Self::EnvironmentProfile => "environment-profile.json",
            Self::ProjectEnvironment => "project-environment.json",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "placement_profile" | "placement-profiles" => Ok(Self::PlacementProfile),
            "call_policy" | "call-policies" => Ok(Self::CallPolicy),
            "environment_profile" | "environment-profiles" => Ok(Self::EnvironmentProfile),
            "project_environment" | "project-environments" => Ok(Self::ProjectEnvironment),
            _ => anyhow::bail!("invalid P10 profile kind"),
        }
    }
}

/// Target entity kinds for immutable profile revision pins in `p10_profile_bindings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum P10BindingTargetKind {
    Agent,
    PolicyProfile,
    Route,
}

impl P10BindingTargetKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::PolicyProfile => "policy_profile",
            Self::Route => "route",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "agent" => Ok(Self::Agent),
            "policy_profile" => Ok(Self::PolicyProfile),
            "route" => Ok(Self::Route),
            _ => anyhow::bail!("invalid P10 binding target kind"),
        }
    }
}

/// Explicitly bounded scope attached to a non-owner Account Grant (`req-v2a106`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct P10AccountGrantScope {
    pub runtime: Option<String>,
    pub provider: Option<String>,
    pub credential_realm: Option<String>,
    pub workspace_ids: Vec<String>,
    pub allow_agent_initiated: bool,
}

/// Hard numeric limits attached to an Account Grant (`req-v2a106`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct P10AccountGrantLimits {
    pub max_usd_micros: Option<i64>,
    pub max_tokens: Option<i64>,
    pub max_concurrency: Option<u32>,
    pub max_requests_per_window: Option<u32>,
    pub window_seconds: Option<u64>,
}

/// Full owner-scoped Account Grant record (`p10_account_grants`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P10AccountGrantRecord {
    pub owner_user_id: String,
    pub grant_id: String,
    pub grantee_principal: String,
    pub account_id: String,
    pub credential_id: String,
    pub entitlement_id: String,
    pub credential_schema: String,
    pub allowed_tasks: Vec<String>,
    pub allowed_agents: Vec<String>,
    pub allowed_offerings: Vec<String>,
    pub scope: P10AccountGrantScope,
    pub limits: P10AccountGrantLimits,
    pub expires_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
    pub revision: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Strictly redacted grantee view of an active Account Grant.
/// Exposes zero owner secrets, credential IDs, browsers, residency, Sessions,
/// or owner metrics (`req-v2a106`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P10GranteeGrantView {
    pub grant_id: String,
    pub account_id: String,
    pub entitlement_id: String,
    pub credential_schema: String,
    pub allowed_tasks: Vec<String>,
    pub allowed_agents: Vec<String>,
    pub allowed_offerings: Vec<String>,
    pub scope: P10AccountGrantScope,
    pub limits: P10AccountGrantLimits,
    pub expires_at_ms: i64,
    pub revision: i64,
}

impl From<&P10AccountGrantRecord> for P10GranteeGrantView {
    fn from(r: &P10AccountGrantRecord) -> Self {
        Self {
            grant_id: r.grant_id.clone(),
            account_id: r.account_id.clone(),
            entitlement_id: r.entitlement_id.clone(),
            credential_schema: r.credential_schema.clone(),
            allowed_tasks: r.allowed_tasks.clone(),
            allowed_agents: r.allowed_agents.clone(),
            allowed_offerings: r.allowed_offerings.clone(),
            scope: r.scope.clone(),
            limits: r.limits.clone(),
            expires_at_ms: r.expires_at_ms,
            revision: r.revision,
        }
    }
}

/// Input for issuing an owner-scoped non-owner Account Grant.
#[derive(Debug, Clone)]
pub struct NewP10AccountGrant {
    pub owner_user_id: String,
    pub grant_id: Option<String>,
    pub grantee_principal: String,
    pub account_id: String,
    pub credential_id: String,
    pub entitlement_id: String,
    pub credential_schema: String,
    pub allowed_tasks: Vec<String>,
    pub allowed_agents: Vec<String>,
    pub allowed_offerings: Vec<String>,
    pub scope: P10AccountGrantScope,
    pub limits: P10AccountGrantLimits,
    pub expires_at_ms: i64,
    pub now_ms: i64,
}

/// Exact pinned dependency revision for a P10 Portolan B profile (`req-v2a108`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct P10ProfileDependency {
    pub kind: P10ProfileKind,
    pub slug: String,
    pub revision: i64,
}

impl P10ProfileDependency {
    pub fn portolan_ref(&self) -> String {
        format!("{}/{}", self.kind.portolan_kind(), self.slug)
    }
}

/// Versioned Portolan B management profile record (`p10_management_profiles`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P10ManagementProfileRecord {
    pub owner_user_id: String,
    pub kind: P10ProfileKind,
    pub slug: String,
    pub revision: i64,
    pub payload_json: String,
    pub dependencies: Vec<P10ProfileDependency>,
    pub payload_digest: String,
    pub archived: bool,
    pub actor_id: String,
    pub created_at_ms: i64,
    pub operation_id: String,
}

/// Request to append a new revision to a Portolan B management profile.
#[derive(Debug, Clone)]
pub struct PutP10ManagementProfile {
    pub owner_user_id: String,
    pub kind: P10ProfileKind,
    pub slug: String,
    pub expected_revision: i64,
    pub payload_json: String,
    pub dependencies: Vec<P10ProfileDependency>,
    pub payload_digest: String,
    pub archived: bool,
    pub actor_id: String,
    pub operation_id: String,
    pub agent_session: Option<String>,
    pub portolan_base: Option<i64>,
    pub portolan_digest: Option<String>,
    pub privileged: bool,
    pub now_ms: i64,
}

/// Result of a CAS profile write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum P10ProfileWriteOutcome {
    Applied(P10ManagementProfileRecord),
    Replayed(P10ManagementProfileRecord),
    Conflict { current_revision: i64 },
}

/// Immutable profile revision pin (`p10_profile_bindings`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P10ProfileBindingRecord {
    pub owner_user_id: String,
    pub target_kind: P10BindingTargetKind,
    pub target_id: String,
    pub target_revision: i64,
    pub profile_kind: P10ProfileKind,
    pub profile_slug: String,
    pub profile_revision: i64,
    pub payload_digest: String,
    pub created_at_ms: i64,
}

/// Request to pin a profile revision onto an Agent, Policy Profile, or Route revision.
#[derive(Debug, Clone)]
pub struct NewP10ProfileBinding {
    pub owner_user_id: String,
    pub target_kind: P10BindingTargetKind,
    pub target_id: String,
    pub target_revision: i64,
    pub profile_kind: P10ProfileKind,
    pub profile_slug: String,
    pub profile_revision: i64,
    pub payload_digest: String,
    pub operation_id: String,
    pub agent_session: Option<String>,
    pub privileged: bool,
    pub portolan_base: Option<i64>,
    pub portolan_digest: Option<String>,
    pub expected_prior_digest: Option<String>,
    pub now_ms: i64,
}

/// Durable authoritative ceiling snapshots resolved from host, owner, and user state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P10AuthoritativeCeilings {
    pub host_revision: u64,
    pub owner_revision: u64,
    pub user_revision: u64,
    pub enrolled_machines: BTreeSet<String>,
    pub owner_offerings: BTreeSet<String>,
    pub max_depth: u64,
    pub design_rounds: u64,
    pub implementation_rounds: u64,
    pub max_age_seconds: u64,
    pub max_cpu_millis: u64,
    pub max_memory_mib: u64,
    pub max_slots: u64,
}

/// Per-`(pool, window_id, kind)` budget accounting summary without double counting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P10BudgetPoolSummary {
    pub pool: String,
    pub window_id: String,
    pub kind: String,
    pub limit_amount: i64,
    pub settled_amount: i64,
    pub reserved_amount: i64,
    pub unknown_amount: i64,
    pub remaining_amount: i64,
    pub is_current_window: bool,
}

/// A binding attached to a target's exact current revision, paired with its
/// resolved management profile record (or `None` if missing/unavailable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P10CurrentTargetBinding {
    pub binding: P10ProfileBindingRecord,
    pub profile: Option<P10ManagementProfileRecord>,
    pub head_archived: bool,
}

/// Owner-only budget and admission summary metrics (`req-v2a107`, `req-v2a108`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P10OwnerAdmissionMetrics {
    pub owner_user_id: String,
    pub pools: Vec<P10BudgetPoolSummary>,
    pub total_settled_usd_micros: i64,
    pub total_reserved_usd_micros: i64,
    pub total_unknown_usd_micros: i64,
    pub total_remaining_usd_micros: Option<i64>,
    pub tightest_remaining_usd_micros: Option<i64>,
    pub admitted_count: i64,
    pub denied_count: i64,
    pub deferred_count: i64,
    pub active_freezes: i64,
    pub active_freeze_scopes: Vec<(String, String)>,
    pub live_cutover_enabled: bool,
}

pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.chars().any(char::is_control)
        && value.trim() == value
}

pub fn valid_slug(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

pub fn is_lower_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Explicit allowlist of ordinary API key schemas eligible for non-owner Account Grants.
/// Protected owner-only schemas (`claude-code-auth*`, `antigravity-auth*`,
/// `pi-google-ai-ultra*`, official Anthropic, `claude-deepseek`, and all OAuth/subscription
/// schemas) are strictly rejected fail-closed (`req-v2a102`, `req-v2a106`).
const SHAREABLE_GRANT_SCHEMAS: &[&str] = &[
    "ordinary-api-key-v1",
    "openai-api-key-v1",
    "openrouter-api-key-v1",
    "custom-api-key-v1",
    "gemini-api-key-v1",
    "shareable_key",
    "shareable-key-v1",
];

pub fn is_account_owner_only_schema(schema: &str) -> bool {
    let lower = schema.trim().to_ascii_lowercase();
    lower.starts_with("claude-code-auth")
        || lower.starts_with("claude_code_auth")
        || lower.starts_with("antigravity-auth")
        || lower.starts_with("antigravity_auth")
        || lower.starts_with("pi-google-ai-ultra")
        || lower.starts_with("pi_google_ai_ultra")
        || lower.starts_with("anthropic-oauth")
        || lower.starts_with("anthropic_oauth")
        || lower.starts_with("anthropic-api-key")
        || lower.starts_with("anthropic_api_key")
        || lower.starts_with("claude-subscription")
        || lower.starts_with("anthropic-subscription")
        || lower.starts_with("claude-deepseek")
        || lower.starts_with("deepseek-api-key")
}

pub fn validate_grant_input(req: &NewP10AccountGrant) -> Result<()> {
    ensure!(
        valid_id(&req.owner_user_id)
            && valid_id(&req.grantee_principal)
            && req.owner_user_id != req.grantee_principal
            && valid_id(&req.account_id)
            && valid_id(&req.credential_id)
            && valid_id(&req.entitlement_id)
            && valid_id(&req.credential_schema),
        "invalid_grant_identity"
    );
    if let Some(ref gid) = req.grant_id {
        ensure!(valid_id(gid), "invalid_grant_id");
    }
    ensure!(
        req.now_ms > 0 && req.expires_at_ms > req.now_ms,
        "invalid_grant_expiry"
    );
    let schema_lower = req.credential_schema.to_ascii_lowercase();
    let runtime_is_pi = req
        .scope
        .runtime
        .as_deref()
        .is_some_and(|r| matches!(r.to_ascii_lowercase().as_str(), "pi" | "matrix-pi"))
        || req
            .scope
            .provider
            .as_deref()
            .is_some_and(|p| p.to_ascii_lowercase().contains("matrix-pi"));
    let anthropic_or_oauth = req
        .scope
        .credential_realm
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case("anthropic"))
        || schema_lower.contains("anthropic")
        || schema_lower.contains("oauth")
        || schema_lower.contains("claude");
    ensure!(
        !(runtime_is_pi && anthropic_or_oauth),
        "forbidden_pi_anthropic_oauth"
    );
    ensure!(
        !is_account_owner_only_schema(&req.credential_schema),
        "account_owner_only_schema"
    );
    ensure!(
        SHAREABLE_GRANT_SCHEMAS.contains(&schema_lower.as_str()),
        "unshareable_credential_schema"
    );
    for list in [
        &req.allowed_tasks,
        &req.allowed_agents,
        &req.allowed_offerings,
        &req.scope.workspace_ids,
    ] {
        ensure!(list.len() <= 128, "grant_list_too_large");
        let mut seen = BTreeSet::new();
        for item in list {
            ensure!(
                valid_id(item) && seen.insert(item),
                "invalid_grant_list_item"
            );
        }
    }
    ensure!(
        req.limits.max_usd_micros.is_none_or(|v| v >= 0)
            && req.limits.max_tokens.is_none_or(|v| v >= 0)
            && req.limits.max_concurrency.is_none_or(|v| v > 0)
            && req.limits.max_requests_per_window.is_none_or(|v| v > 0)
            && req.limits.window_seconds.is_none_or(|v| v > 0),
        "invalid_grant_limits"
    );
    Ok(())
}

/// Validate authoritative stored account/credential/entitlement state before
/// issuing a non-owner Account Grant (`req-v2a102`, `req-v2a106`).
/// Never trusts caller-supplied schema, provider, runtime, or realm.
pub fn validate_stored_grant_authority(
    req: &NewP10AccountGrant,
    stored_schema: &str,
    stored_vendor: &str,
    stored_runtime: &str,
    stored_realm: &str,
) -> Result<(String, P10AccountGrantScope)> {
    let schema_lower = stored_schema.trim().to_ascii_lowercase();
    let vendor_lower = stored_vendor.trim().to_ascii_lowercase();
    let runtime_lower = stored_runtime.trim().to_ascii_lowercase();
    let realm_lower = stored_realm.trim().to_ascii_lowercase();

    ensure!(
        !is_account_owner_only_schema(&schema_lower),
        "account_owner_only_schema"
    );
    ensure!(
        SHAREABLE_GRANT_SCHEMAS.contains(&schema_lower.as_str()),
        "unshareable_credential_schema"
    );
    let runtime_is_pi =
        matches!(runtime_lower.as_str(), "pi" | "matrix-pi") || vendor_lower.contains("matrix-pi");
    let anthropic_or_oauth = realm_lower == "anthropic"
        || vendor_lower == "anthropic"
        || schema_lower.contains("anthropic")
        || schema_lower.contains("oauth")
        || schema_lower.contains("claude");
    ensure!(
        !(runtime_is_pi && anthropic_or_oauth),
        "forbidden_pi_anthropic_oauth"
    );
    ensure!(
        vendor_lower != "anthropic" && realm_lower == "ordinary",
        "account_owner_only_schema"
    );

    // Reject any mismatch between caller-declared fields and authoritative stored state.
    ensure!(
        req.credential_schema
            .trim()
            .eq_ignore_ascii_case(&schema_lower),
        "credential_schema_mismatch"
    );
    if let Some(ref caller_provider) = req.scope.provider {
        ensure!(
            caller_provider.trim().eq_ignore_ascii_case(&vendor_lower),
            "provider_scope_mismatch"
        );
    }
    if let Some(ref caller_runtime) = req.scope.runtime {
        let cr = caller_runtime.trim().to_ascii_lowercase();
        let runtime_matches = cr == runtime_lower
            || (cr == "pi" && runtime_lower == "matrix-pi")
            || (cr == "matrix-pi" && runtime_lower == "pi");
        ensure!(runtime_matches, "runtime_scope_mismatch");
    }
    if let Some(ref caller_realm) = req.scope.credential_realm {
        ensure!(
            caller_realm.trim().eq_ignore_ascii_case(&realm_lower),
            "realm_scope_mismatch"
        );
    }

    let mut derived_scope = req.scope.clone();
    derived_scope.runtime = Some(runtime_lower);
    derived_scope.provider = Some(vendor_lower);
    derived_scope.credential_realm = Some(realm_lower);
    Ok((schema_lower, derived_scope))
}

fn canonical_json_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap_or_default(),
                        canonical_json_value(&map[k])
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        serde_json::Value::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(canonical_json_value).collect();
            format!("[{}]", parts.join(","))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Normalize and validate profile dependency pins (sorted, unique, valid slugs/revisions).
pub fn normalize_dependencies(deps: &[P10ProfileDependency]) -> Result<Vec<P10ProfileDependency>> {
    ensure!(deps.len() <= 32, "too_many_dependencies");
    let mut out = deps.to_vec();
    out.sort();
    for dep in &out {
        ensure!(
            valid_slug(&dep.slug)
                && dep.revision > 0
                && dep.kind != P10ProfileKind::ProjectEnvironment,
            "invalid_dependency"
        );
    }
    let before = out.len();
    out.dedup_by(|a, b| a.kind == b.kind && a.slug == b.slug);
    ensure!(out.len() == before, "duplicate_dependency");
    Ok(out)
}

/// Compute the canonical SHA-256 payload digest committing to BOTH `fields`
/// and exact pinned `dependencies` (`req-v2a108`).
pub fn compute_profile_payload_digest(
    payload_json: &str,
    dependencies: &[P10ProfileDependency],
) -> Result<String> {
    let fields: serde_json::Value = serde_json::from_str(payload_json)?;
    ensure!(fields.is_object(), "profile payload must be a JSON object");
    let deps = normalize_dependencies(dependencies)?;
    let envelope = serde_json::json!({
        "dependencies": deps,
        "fields": fields,
    });
    let canonical = canonical_json_value(&envelope);
    Ok(crate::digest::hex_sha256(canonical.as_bytes()))
}

/// Build the canonical Portolan B document JSON for a P10 management profile,
/// preserving exact dependency references for lossless checkout round-trips.
pub fn portolan_profile_projection(
    kind: P10ProfileKind,
    slug: &str,
    payload_json: &str,
    dependencies: &[P10ProfileDependency],
    archived: bool,
) -> Result<String> {
    if archived {
        return Ok(super::super::portolan::tombstone(
            kind.portolan_kind(),
            slug,
        ));
    }
    let fields: serde_json::Value = serde_json::from_str(payload_json)?;
    ensure!(fields.is_object(), "profile payload must be a JSON object");
    let deps = normalize_dependencies(dependencies)?;
    let mut doc = serde_json::Map::new();
    doc.insert("version".into(), serde_json::json!(1));
    doc.insert("kind".into(), serde_json::json!(kind.portolan_kind()));
    doc.insert("id".into(), serde_json::json!(slug));
    doc.insert("fields".into(), fields);
    if !deps.is_empty() {
        let dep_refs: Vec<String> = deps
            .iter()
            .map(P10ProfileDependency::portolan_ref)
            .collect();
        doc.insert("dependencies".into(), serde_json::json!(dep_refs));
    }
    Ok(canonical_json_value(&serde_json::Value::Object(doc)))
}
