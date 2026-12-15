//! OpenRouter large catalog ingestion & paging, trusted revisioned lineage
//! resolution, auto/unmapped/untested fence, Serving Host & ZDR pins, and
//! full-scratch Route fallback reauthorization (req-v2p902, req-v2p903, req-v2p905).
pub use crate::supply::pi::{ServingHostPin, reject_byok_options};
use crate::{
    store::{
        Store,
        supply::{Card, Choice, Evidence, Facet, Lineage, Pin, Protocol, Selector, Task},
    },
    supply::{
        Floor, HostProof, SupplyV1,
        descriptor::Verified,
        destination,
        pi::{Inference, validate_serving_host_pin},
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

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
pub struct OpenRouterCatalogEntry {
    pub remote_id: String,
    pub context_window: u32,
    pub pricing_revision: i64,
    pub data_policy: String,
    pub zdr_supported: bool,
    #[serde(default)]
    pub serving_hosts: Vec<String>,
}

/// Validate Serving Host and data-policy (ZDR) pins before dispatch and build
/// the closed OpenRouter request payload. Fails closed on unenforceable pins
/// or any relaxation attempt. Never scans user prompt text for BYOK keywords.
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
    Inference {
        descriptor,
        account_id: None,
        model: remote_id,
        input,
    }
    .body_with_pin(
        Some(("openrouter-request", 1)),
        Some(offering_data_policy),
        supported_hosts,
        pin,
    )
}

/// Idempotently ingest a large OpenRouter discovery catalog into immutable Model
/// and Offering revisions in one transaction without altering origin, credentials,
/// lineage authority, grants, or Agent shortlists. Capabilities stay Discovered
/// until independently verified; supported `serving_hosts` are persisted with
/// each Offering revision.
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
    let placeholder = Pin {
        id: "mdl_pending".into(),
        revision: 1,
    };
    let mut pairs = Vec::with_capacity(entries.len());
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
        let model_card = Card::Model {
            canonical_id,
            maker,
            lineage: precision,
        };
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
        let offer_card = Card::Offering {
            provider: provider.clone(),
            model: placeholder.clone(),
            remote_id: entry.remote_id.clone(),
            endpoint: endpoint.clone(),
            protocol: Protocol::OpenaiChat,
            pricing_revision: entry.pricing_revision,
            context_window: entry.context_window,
            data_policy,
            capabilities,
            task: Task::Agentic,
            serving_hosts: entry.serving_hosts.clone(),
        };
        pairs.push((model_card, offer_card));
    }
    db.ingest_catalog_offerings(owner, provider, &pairs).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillingClass {
    Subscription,
    PaidApi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateAttemptState {
    Untried,
    ProvenNotDispatched,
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
    pub descriptor_account_id: Option<&'a str>,
    pub supply_v1: SupplyV1,
    pub host_proof: Option<&'a HostProof<'a>>,
    pub billing: BillingClass,
    pub permitted: bool,
    pub agent_initiated_allowed: bool,
    pub quota_available: bool,
    pub spend_cap_usd_micros: Option<i64>,
    pub estimated_cost_usd_micros: i64,
    pub serving_host_pin: Option<&'a ServingHostPin>,
    pub prior_attempt: CandidateAttemptState,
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
/// Checks ALL candidates (including index 0) for `DispatchedOrUncertain` before
/// advancing or re-selecting; skips candidates with `ProvenNotDispatched`; requires
/// scoped explicit owner approval for Subscription -> Paid API transitions.
pub async fn evaluate_route_with_fallback(
    db: &Store,
    ctx: &RouteEvaluationContext<'_>,
    resolver: &impl destination::Resolver,
    candidates: &[RouteCandidate<'_>],
) -> Result<RouteDecision> {
    let mut refusals = Vec::new();
    for candidate in candidates {
        if candidate.prior_attempt == CandidateAttemptState::DispatchedOrUncertain {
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
    }
    for (idx, candidate) in candidates.iter().enumerate() {
        if candidate.prior_attempt == CandidateAttemptState::ProvenNotDispatched {
            refusals.push(CandidateRefusal {
                agent_id: candidate.agent.id.clone(),
                offering_id: candidate.offering.id.clone(),
                offering_revision: candidate.offering.revision,
                reason: "prior_attempt_failed_before_dispatch".into(),
            });
            continue;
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
    let choice = Choice {
        offering_id: candidate.offering.id.clone(),
        offering_revision: candidate.offering.revision,
    };
    db.select_offering(ctx.owner, &candidate.agent, Selector::Exact(&choice))
        .await?;
    let agent_rev = db
        .agent_revision(ctx.owner, &candidate.agent.id, candidate.agent.revision)
        .await?
        .context("missing_agent_revision")?;
    let account_meta = db
        .account_metadata(ctx.owner, &agent_rev.account_id)
        .await?
        .context("missing_account_metadata")?;
    ensure!(
        account_meta.vendor == candidate.descriptor.key()
            && account_meta.credential_schema == candidate.supply_v1.credential_schema
            && account_meta.credential_lifecycle == "ready",
        "account_provider_mismatch"
    );
    let registry = db.provider_accounts(ctx.owner).await?;
    ensure!(
        registry
            .accounts
            .iter()
            .any(|a| a.id.as_str() == agent_rev.account_id && a.available()),
        "account_unavailable"
    );
    let floor: Floor = candidate.supply_v1.floor(Some(candidate.descriptor))?;
    floor.admit(candidate.host_proof)?;
    let endpoint = candidate
        .descriptor
        .endpoint(candidate.descriptor_account_id)?;
    destination::pin(&endpoint, resolver)?;
    let (offering_card, persisted_pin) = db
        .supply_offering_revision_with_pin(ctx.owner, &candidate.offering)
        .await?;
    let (latest_rev, _, latest_pin) = db
        .latest_offering_revision_with_pin(ctx.owner, &candidate.offering.id)
        .await?;
    ensure!(
        latest_rev == candidate.offering.revision || latest_pin == persisted_pin,
        "stale_offering_serving_host_pin"
    );
    let Card::Offering {
        provider,
        model,
        remote_id,
        endpoint: offering_endpoint,
        protocol,
        data_policy,
        capabilities,
        task,
        serving_hosts,
        ..
    } = offering_card
    else {
        bail!("missing_offering_revision");
    };
    ensure!(task == Task::Agentic, "non_agentic_route_offering");
    ensure!(
        offering_endpoint == endpoint.as_str()
            && serde_json::to_value(protocol)?
                == serde_json::to_value(candidate.descriptor.protocol())?
            && agent_rev.backend_id == candidate.descriptor.backend()?,
        "offering_endpoint_or_protocol_mismatch"
    );
    ensure!(
        matches!(
            db.supply_revision(ctx.owner, Facet::Provider, &provider).await?,
            Card::Provider { provider_key, descriptor_digest, .. }
                if provider_key == candidate.descriptor.key()
                    && descriptor_digest == candidate.descriptor.digest()
        ),
        "provider_descriptor_mismatch"
    );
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
    let effective_pin = match (&persisted_pin, candidate.serving_host_pin) {
        (Some(stored), Some(requested)) => {
            ensure!(stored == requested, "serving_host_pin_mismatch");
            Some(stored)
        }
        (Some(stored), None) => Some(stored),
        (None, requested) => requested,
    };
    if let Some(pin) = effective_pin {
        validate_serving_host_pin(
            candidate.descriptor,
            Some(&data_policy),
            &serving_hosts,
            pin,
        )?;
    }
    Ok(())
}
