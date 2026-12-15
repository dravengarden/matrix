//! OpenRouter large catalog ingestion & paging, trusted revisioned lineage
//! resolution, auto/unmapped/untested fence, Serving Host & ZDR pins, and
//! full-scratch Route fallback reauthorization (req-v2p902, req-v2p903, req-v2p905).
use crate::{
    store::{
        Store,
        supply::{Card, Evidence, Facet, Lineage, Pin, Protocol, Task},
    },
    supply::{Floor, HostProof, SupplyV1, descriptor::Verified, destination},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFamily {
    Claude,
    Fable,
    Astra,
    Sol,
    Gemini,
    DeepSeek,
    Grok,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffortLevel {
    Low,
    Medium,
    High,
    XHigh,
    Max,
    Ultra,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    Routine,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineageRecord {
    pub canonical_id: String,
    pub maker: String,
    pub family: ModelFamily,
    pub precision: Lineage,
}

/// Trusted revisioned mapping from exact `(provider_key, remote_id)` to Model lineage.
/// Never matches by string similarity, substring, prefix, or normalization.
#[derive(Debug, Clone, Default)]
pub struct LineageRegistry {
    revision: u64,
    exact: BTreeMap<(String, String), LineageRecord>,
}

impl LineageRegistry {
    pub fn new(revision: u64) -> Result<Self> {
        ensure!(revision > 0, "lineage registry revision must be positive");
        Ok(Self {
            revision,
            exact: BTreeMap::new(),
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn register(
        &mut self,
        provider_key: impl Into<String>,
        remote_id: impl Into<String>,
        record: LineageRecord,
    ) -> Result<()> {
        let provider_key = provider_key.into();
        let remote_id = remote_id.into();
        ensure!(
            !is_dynamic_target(&remote_id),
            "dynamic target must always remain Unknown lineage"
        );
        ensure!(
            !provider_key.is_empty()
                && !remote_id.is_empty()
                && !record.canonical_id.is_empty()
                && !record.maker.is_empty(),
            "invalid lineage mapping"
        );
        ensure!(
            self.exact
                .insert((provider_key, remote_id), record)
                .is_none(),
            "duplicate lineage mapping"
        );
        Ok(())
    }

    pub fn resolve(&self, provider_key: &str, remote_id: &str) -> Option<&LineageRecord> {
        if is_dynamic_target(remote_id) {
            return None;
        }
        self.exact
            .get(&(provider_key.to_owned(), remote_id.to_owned()))
    }
}

pub fn is_dynamic_target(remote_id: &str) -> bool {
    let trimmed = remote_id.trim();
    trimmed == "openrouter/auto"
        || trimmed == "auto"
        || trimmed.ends_with("/auto")
        || trimmed.contains(":auto")
}

/// Only `Exact` lineage with identical `canonical_id` may substitute for the same model.
pub fn can_substitute_model(
    source: Option<&LineageRecord>,
    candidate: Option<&LineageRecord>,
) -> bool {
    match (source, candidate) {
        (Some(a), Some(b)) => {
            a.precision == Lineage::Exact
                && b.precision == Lineage::Exact
                && a.canonical_id == b.canonical_id
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateCheckRequest {
    pub risk: RiskTier,
    pub effort: EffortLevel,
    pub explicit_fable_request: bool,
    pub explicit_owner_effort_approval: bool,
    pub author_family: Option<ModelFamily>,
    pub is_review: bool,
}

/// Enforce mandatory lineage gates (same-family review exclusion across Providers,
/// Fable explicit-request gate, Astra effort/risk ceilings). Unresolved mandatory
/// gates fail closed; Family precision applies the strictest gate for that family.
pub fn check_lineage_gates(
    resolved: Option<&LineageRecord>,
    request: &GateCheckRequest,
) -> Result<()> {
    let Some(record) = resolved else {
        if request.is_review {
            bail!("unresolved_reviewer_lineage");
        }
        bail!("unresolved_mandatory_lineage_gate");
    };
    if record.precision == Lineage::Unknown {
        bail!("unresolved_mandatory_lineage_gate");
    }
    if request.is_review {
        let author = request
            .author_family
            .context("missing_author_lineage_for_review")?;
        ensure!(
            record.family != author,
            "same_family_review_excluded_across_providers"
        );
    }
    match record.family {
        ModelFamily::Fable => {
            ensure!(
                request.explicit_fable_request,
                "fable_explicit_user_request_required"
            );
        }
        ModelFamily::Astra => {
            if request.effort >= EffortLevel::XHigh {
                ensure!(
                    request.explicit_owner_effort_approval,
                    "astra_max_approval_required"
                );
            }
            if request.risk == RiskTier::Routine {
                ensure!(
                    request.effort <= EffortLevel::Medium,
                    "astra_routine_effort_ceiling"
                );
            }
            if request.risk == RiskTier::High
                && record.precision == Lineage::Family
                && request.effort > EffortLevel::Medium
                && !request.explicit_owner_effort_approval
            {
                bail!("astra_family_strictest_gate_requires_approval");
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionContext {
    AgentDefault,
    Route,
    Review,
    Delegation,
    Automation,
    ExplicitOwnerManualPerUse {
        owner_confirmed_this_use: bool,
        warning_acknowledged: bool,
    },
}

/// Fence `openrouter/auto`, unmapped (`Unknown` lineage), and untested Offerings
/// (lacking Verified evidence) to explicit owner manual selection per use.
/// Unsupported or conflicting evidence always denies, even for manual use.
pub fn check_offering_fence(
    remote_id: &str,
    lineage: Lineage,
    agentic_evidence: Evidence,
    context: SelectionContext,
) -> Result<()> {
    ensure!(
        agentic_evidence != Evidence::Unsupported,
        "offering_unsupported_for_agentic"
    );
    let fenced = is_dynamic_target(remote_id)
        || lineage == Lineage::Unknown
        || agentic_evidence != Evidence::Verified;
    if !fenced {
        return Ok(());
    }
    match context {
        SelectionContext::ExplicitOwnerManualPerUse {
            owner_confirmed_this_use,
            warning_acknowledged,
        } => {
            ensure!(
                owner_confirmed_this_use && warning_acknowledged,
                "fenced_offering_requires_explicit_owner_manual_confirmation"
            );
            ensure!(
                matches!(
                    agentic_evidence,
                    Evidence::Declared | Evidence::Discovered | Evidence::Verified
                ),
                "fenced_offering_missing_functional_evidence"
            );
            Ok(())
        }
        SelectionContext::AgentDefault
        | SelectionContext::Route
        | SelectionContext::Review
        | SelectionContext::Delegation
        | SelectionContext::Automation => {
            bail!("fenced_offering_manual_only")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServingHostPin {
    #[serde(default)]
    pub pinned_hosts: Vec<String>,
    #[serde(default)]
    pub allow_fallbacks: bool,
    #[serde(default)]
    pub require_zdr: bool,
    #[serde(default)]
    pub data_collection_deny: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenRouterCatalogEntry {
    pub remote_id: String,
    pub context_window: u32,
    pub pricing_revision: i64,
    pub data_policy: String,
    pub zdr_supported: bool,
    #[serde(default)]
    pub serving_hosts: Vec<String>,
}

/// Reject Anthropic BYOK forwarding options in any untrusted JSON configuration.
pub fn reject_byok_options(raw: &Value) -> Result<()> {
    if let Some(obj) = raw.as_object() {
        for (key, value) in obj {
            let lower = key.to_ascii_lowercase();
            ensure!(
                !lower.contains("byok")
                    && !lower.contains("anthropic_api_key")
                    && !lower.contains("forward_api_key")
                    && !lower.contains("provider_key_forwarding")
                    && !lower.contains("x-anthropic-api-key"),
                "anthropic_byok_forwarding_forbidden"
            );
            reject_byok_options(value)?;
        }
    } else if let Some(arr) = raw.as_array() {
        for item in arr {
            reject_byok_options(item)?;
        }
    } else if let Some(text) = raw.as_str() {
        ensure!(
            !text.contains("sk-ant-") && !text.contains("gateway.ai.cloudflare.com"),
            "anthropic_byok_forwarding_forbidden"
        );
    }
    Ok(())
}

fn valid_serving_host(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

/// Validate Serving Host and data-policy (ZDR) pins before dispatch and build
/// the closed OpenRouter request payload. Fails closed on unenforceable pins
/// or any relaxation attempt.
pub fn build_openrouter_request_body(
    descriptor: &Verified,
    remote_id: &str,
    input: &str,
    offering_data_policy: &str,
    supported_hosts: &[String],
    pin: Option<&ServingHostPin>,
) -> Result<Value> {
    ensure!(
        descriptor.key() == "openrouter" && !remote_id.is_empty() && !input.is_empty(),
        "invalid openrouter request"
    );
    let mut body = Map::new();
    body.insert("model".into(), Value::String(remote_id.into()));
    body.insert(
        "messages".into(),
        json!([{"role": "user", "content": input}]),
    );
    if let Some(pin) = pin {
        let mut routing = Map::new();
        if !pin.pinned_hosts.is_empty() {
            ensure!(
                descriptor.supports_serving_host_pin(),
                "serving_host_pin_unsupported"
            );
            ensure!(!pin.allow_fallbacks, "serving_host_pin_relaxation_refused");
            let mut dedup = BTreeSet::new();
            for host in &pin.pinned_hosts {
                ensure!(
                    valid_serving_host(host)
                        && dedup.insert(host.clone())
                        && supported_hosts.iter().any(|h| h == host),
                    "unenforceable_serving_host_pin"
                );
            }
            routing.insert("order".into(), json!(pin.pinned_hosts));
            routing.insert("only".into(), json!(pin.pinned_hosts));
            routing.insert("allow_fallbacks".into(), Value::Bool(false));
        }
        if pin.require_zdr {
            ensure!(
                descriptor.supports_zdr_pin() && offering_data_policy == "zdr",
                "unenforceable_zdr_pin"
            );
            ensure!(!pin.allow_fallbacks, "zdr_pin_relaxation_refused");
            routing.insert("zdr".into(), Value::Bool(true));
            routing.insert("allow_fallbacks".into(), Value::Bool(false));
        }
        if pin.data_collection_deny {
            routing.insert("data_collection".into(), Value::String("deny".into()));
        }
        if !routing.is_empty() {
            body.insert("provider".into(), Value::Object(routing));
        }
    }
    let payload = Value::Object(body);
    reject_byok_options(&payload)?;
    Ok(payload)
}

/// Ingest a large OpenRouter discovery catalog into immutable Model and Offering
/// revisions without altering origin, credentials, lineage authority, grants,
/// or Agent shortlists. Capabilities stay Discovered until independently verified.
pub async fn ingest_openrouter_catalog(
    db: &Store,
    owner: &str,
    provider: &Pin,
    descriptor: &Verified,
    lineage: &LineageRegistry,
    entries: &[OpenRouterCatalogEntry],
) -> Result<Vec<Pin>> {
    ensure!(
        descriptor.key() == "openrouter" && !entries.is_empty() && entries.len() <= 2000,
        "invalid catalog batch"
    );
    let endpoint = descriptor.endpoint(None)?.to_string();
    let mut pins = Vec::with_capacity(entries.len());
    for entry in entries {
        ensure!(
            !entry.remote_id.is_empty()
                && entry.remote_id.len() <= 128
                && entry.context_window > 0
                && entry.pricing_revision > 0,
            "invalid catalog entry"
        );
        let resolved = lineage.resolve(descriptor.key(), &entry.remote_id);
        let (canonical_id, maker, precision) = match resolved {
            Some(rec) => (rec.canonical_id.clone(), rec.maker.clone(), rec.precision),
            None => (
                format!("unmapped:{}", entry.remote_id),
                "unknown".into(),
                Lineage::Unknown,
            ),
        };
        let model_pin = db
            .append_supply(
                owner,
                None,
                &Card::Model {
                    canonical_id,
                    maker,
                    lineage: precision,
                },
            )
            .await?;
        let mut capabilities = BTreeMap::new();
        capabilities.insert("agentic".into(), Evidence::Discovered);
        if entry.zdr_supported {
            capabilities.insert("zdr".into(), Evidence::Discovered);
        }
        let data_policy = if entry.zdr_supported {
            "zdr".into()
        } else {
            entry.data_policy.clone()
        };
        let offering_pin = db
            .append_supply(
                owner,
                None,
                &Card::Offering {
                    provider: provider.clone(),
                    model: model_pin,
                    remote_id: entry.remote_id.clone(),
                    endpoint: endpoint.clone(),
                    protocol: Protocol::OpenaiChat,
                    pricing_revision: entry.pricing_revision,
                    context_window: entry.context_window,
                    data_policy,
                    capabilities,
                    task: Task::Agentic,
                },
            )
            .await?;
        pins.push(offering_pin);
    }
    Ok(pins)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillingClass {
    Subscription,
    PaidApi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchPhase {
    NotDispatched,
    DispatchedOrUncertain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidFallbackAuthorization {
    pub route_id: String,
    pub route_revision: i64,
    pub target_agent_id: String,
    pub target_offering_id: String,
    pub target_offering_revision: i64,
    pub cap_usd_micros: i64,
    pub expires_at_ms: i64,
    pub owner_confirmed: bool,
}

pub struct RouteCandidate<'a> {
    pub agent: Pin,
    pub offering: Pin,
    pub descriptor: &'a Verified,
    pub supply_v1: SupplyV1,
    pub host_proof: Option<&'a HostProof<'a>>,
    pub billing: BillingClass,
    pub permitted: bool,
    pub agent_initiated_allowed: bool,
    pub quota_available: bool,
    pub spend_cap_usd_micros: Option<i64>,
    pub estimated_cost_usd_micros: i64,
    pub supported_hosts: &'a [String],
    pub serving_host_pin: Option<&'a ServingHostPin>,
    pub prior_attempt_phase: DispatchPhase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateRefusal {
    pub agent_id: String,
    pub offering_id: String,
    pub offering_revision: i64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDecision {
    pub selected: Option<(Pin, Pin)>,
    pub refusals: Vec<CandidateRefusal>,
}

pub struct RouteEvaluationContext<'a> {
    pub owner: &'a str,
    pub route_id: &'a str,
    pub route_revision: i64,
    pub primary_billing: BillingClass,
    pub selection: SelectionContext,
    pub gates: GateCheckRequest,
    pub lineage: &'a LineageRegistry,
    pub paid_fallback_auth: Option<&'a PaidFallbackAuthorization>,
    pub now_ms: i64,
}

/// Evaluate Route candidates with full-scratch reauthorization before every fallback.
/// Never advances after dispatch effects begin or on uncertain state; requires
/// scoped explicit owner approval for Subscription -> Paid API transitions.
pub async fn evaluate_route_with_fallback(
    db: &Store,
    ctx: &RouteEvaluationContext<'_>,
    resolver: &impl destination::Resolver,
    candidates: &[RouteCandidate<'_>],
) -> Result<RouteDecision> {
    let mut refusals = Vec::new();
    for (idx, candidate) in candidates.iter().enumerate() {
        if idx > 0 && candidate.prior_attempt_phase == DispatchPhase::DispatchedOrUncertain {
            refusals.push(CandidateRefusal {
                agent_id: candidate.agent.id.clone(),
                offering_id: candidate.offering.id.clone(),
                offering_revision: candidate.offering.revision,
                reason: "cannot_fallback_after_dispatched_or_uncertain".into(),
            });
            return Ok(RouteDecision {
                selected: None,
                refusals,
            });
        }
        match reauthorize_candidate(db, ctx, resolver, candidate, idx > 0).await {
            Ok(()) => {
                return Ok(RouteDecision {
                    selected: Some((candidate.agent.clone(), candidate.offering.clone())),
                    refusals,
                });
            }
            Err(err) => {
                refusals.push(CandidateRefusal {
                    agent_id: candidate.agent.id.clone(),
                    offering_id: candidate.offering.id.clone(),
                    offering_revision: candidate.offering.revision,
                    reason: err.to_string(),
                });
            }
        }
    }
    Ok(RouteDecision {
        selected: None,
        refusals,
    })
}

async fn reauthorize_candidate(
    db: &Store,
    ctx: &RouteEvaluationContext<'_>,
    resolver: &impl destination::Resolver,
    candidate: &RouteCandidate<'_>,
    is_fallback: bool,
) -> Result<()> {
    ensure!(candidate.permitted, "permission_denied");
    ensure!(candidate.agent_initiated_allowed, "initiation_denied");
    ensure!(candidate.quota_available, "quota_exhausted");
    ensure!(
        candidate.estimated_cost_usd_micros >= 0,
        "invalid_cost_estimate"
    );
    if let Some(cap) = candidate.spend_cap_usd_micros {
        ensure!(
            candidate.estimated_cost_usd_micros <= cap,
            "spend_cap_exceeded"
        );
    }
    if is_fallback
        && ctx.primary_billing == BillingClass::Subscription
        && candidate.billing == BillingClass::PaidApi
    {
        let auth = ctx
            .paid_fallback_auth
            .context("paid_api_fallback_requires_explicit_owner_approval")?;
        ensure!(
            auth.owner_confirmed
                && auth.route_id == ctx.route_id
                && auth.route_revision == ctx.route_revision
                && auth.target_agent_id == candidate.agent.id
                && auth.target_offering_id == candidate.offering.id
                && auth.target_offering_revision == candidate.offering.revision
                && ctx.now_ms < auth.expires_at_ms
                && auth.cap_usd_micros > 0
                && candidate.estimated_cost_usd_micros <= auth.cap_usd_micros,
            "paid_api_fallback_authorization_mismatch"
        );
    }
    let floor: Floor = candidate.supply_v1.floor(Some(candidate.descriptor))?;
    floor.admit(candidate.host_proof)?;
    let endpoint = candidate.descriptor.endpoint(None)?;
    destination::pin(&endpoint, resolver)?;
    let Card::Offering {
        model,
        remote_id,
        data_policy,
        capabilities,
        task,
        ..
    } = db
        .supply_revision(ctx.owner, Facet::Offering, &candidate.offering)
        .await?
    else {
        bail!("missing_offering_revision");
    };
    ensure!(task == Task::Agentic, "non_agentic_route_offering");
    let Card::Model { lineage, .. } = db.supply_revision(ctx.owner, Facet::Model, &model).await?
    else {
        bail!("missing_model_revision");
    };
    let agentic_evidence = capabilities
        .get("agentic")
        .copied()
        .unwrap_or(Evidence::Unknown);
    check_offering_fence(&remote_id, lineage, agentic_evidence, ctx.selection)?;
    let resolved = ctx.lineage.resolve(candidate.descriptor.key(), &remote_id);
    check_lineage_gates(resolved, &ctx.gates)?;
    if candidate.descriptor.key() == "openrouter" {
        build_openrouter_request_body(
            candidate.descriptor,
            &remote_id,
            "probe",
            &data_policy,
            candidate.supported_hosts,
            candidate.serving_host_pin,
        )?;
    } else if candidate.serving_host_pin.is_some() {
        bail!("serving_host_pin_unsupported");
    }
    Ok(())
}
