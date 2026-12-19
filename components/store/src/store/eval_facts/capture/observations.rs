//! Controller producers share the ledger's closed vocabulary and source keys.

use serde::Serialize;
use serde_json::{Value, json};

use super::super::{DimSpec, EvalEnvelope, EvalFact, EvalLane, Family, now_ms};
use crate::managed_calls::Purpose;
use crate::model::{SessionMeta, SessionParentRelation};
use crate::store::experiments::{
    ExperimentMcpCallFact, normalize_error_code, normalize_inner_op, sha256_hex,
};
use crate::store::preferences::skills::catalog;
use matrix_wire::execution_environment::ExecutionBinding;
use matrix_wire::experiment_wire::ExperimentExtensionOverrides;

/// Metadata already held by an emitter. The collector derives keyed identifiers
/// and interns digests off the response path.
#[derive(Clone, Default)]
pub struct SessionContext {
    pub envelope: EvalEnvelope,
    pub workspace_id: Option<String>,
    pub provider_generation_digest: Option<String>,
    config: Option<McpConfig>,
}

impl SessionContext {
    pub fn identified(session_id: &str) -> Self {
        Self {
            envelope: EvalEnvelope {
                session_id: Some(session_id.to_owned()),
                ..EvalEnvelope::default()
            },
            ..Self::default()
        }
    }

    pub fn from_meta(meta: &SessionMeta) -> Self {
        let binding = meta.execution_binding.as_ref();
        let remote = binding.and_then(|binding| binding.decode().ok());
        let colocated = binding.and_then(ExecutionBinding::colocated);
        let managed = binding.and_then(ExecutionBinding::managed_child);
        let automation = binding.and_then(ExecutionBinding::automation_run);
        let origin = if meta.system {
            "system"
        } else if meta.parent_relation == Some(SessionParentRelation::Delegation)
            || meta.delegation_task_id.is_some()
            || meta.is_orchestrated_child()
            || managed.is_some()
            || remote
                .as_ref()
                .is_some_and(|binding| binding.managed.is_some())
        {
            "managed_child"
        } else if automation.is_some() {
            "automation"
        } else {
            "interactive"
        };
        let execution_mode = if let Some(binding) = &remote {
            Some(
                if binding.runtime.machine_id == binding.environment.machine_id {
                    "remote"
                } else {
                    "split"
                },
            )
        } else if colocated.is_some() || managed.is_some() {
            Some("native")
        } else {
            automation.as_ref().map(|run| {
                if run.runtime_machine_id == run.execution_machine_id {
                    "native"
                } else {
                    "split"
                }
            })
        };
        let workspace_id = remote
            .map(|binding| binding.workspace.id)
            .or_else(|| colocated.map(|binding| binding.workspace.id))
            .or_else(|| managed.map(|binding| binding.workspace_id))
            .or_else(|| automation.and_then(|run| run.workspace_id))
            .or_else(|| meta.workspace_id.as_deref().and_then(present));

        Self {
            envelope: EvalEnvelope {
                owner_user_id: meta.owner_user_id.clone(),
                session_id: Some(meta.id.clone()),
                session_created_at_ms: meta.created_at_ms.filter(|&ms| ms > 0),
                agent_no: i32::try_from(meta.active_agent_no)
                    .ok()
                    .filter(|&no| no > 0),
                session_origin: Some(origin.to_owned()),
                provider: present(&meta.provider),
                provider_version: present(&meta.provider_version),
                account_id: (!meta.provider_account_id.is_default())
                    .then(|| meta.provider_account_id.as_str().to_owned()),
                machine_id: present(&meta.machine_id),
                execution_mode: execution_mode.map(str::to_owned),
                ..EvalEnvelope::default()
            },
            workspace_id,
            provider_generation_digest: present(&meta.provider_generation_digest),
            config: None,
        }
    }

    /// Delegation envelopes describe the target Provider. Clear the parent's
    /// Provider-specific details before populating any observed target values.
    #[must_use]
    pub fn target_provider(mut self, provider: &str) -> Self {
        self.envelope.provider = present(provider);
        self.envelope.provider_version = None;
        self.envelope.account_id = None;
        self.provider_generation_digest = None;
        self
    }

    #[must_use]
    pub fn with_mcp_config(
        mut self,
        overrides: Option<&ExperimentExtensionOverrides>,
        capability_policy_digest: Option<String>,
    ) -> Self {
        static SKILLS_DIGEST: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            let digests: std::collections::BTreeMap<_, _> = catalog::SKILLS
                .iter()
                .map(|skill| (skill.id, skill.digest()))
                .collect();
            sha256_hex(&serde_json::to_string(&digests).expect("skill digests serialize"))
        });
        self.config = Some(McpConfig {
            mcp_profile: overrides.and_then(|value| value.cowboy_mcp_profile.clone()),
            mcp_surface: overrides.and_then(|value| value.memory_surface_id.clone()),
            skills_catalog_digest: SKILLS_DIGEST.clone(),
            capability_policy_digest,
        });
        self
    }
}

fn present(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

/// Only provenance for the public MCP surface is interned.
#[derive(Clone, Serialize)]
struct McpConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    mcp_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mcp_surface: Option<String>,
    skills_catalog_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    capability_policy_digest: Option<String>,
}

/// A typed fact plus private enrichment inputs. Only the fact is persisted.
pub struct Observation {
    pub(super) fact: EvalFact,
    pub(super) workspace_id: Option<String>,
    pub(super) provider_generation_digest: Option<String>,
    pub(super) config: Option<Value>,
    pub(super) finding_path: Option<String>,
}

impl Observation {
    pub fn new(
        family: Family,
        observed_at_ms: i64,
        source_key: &impl Serialize,
        context: SessionContext,
    ) -> Option<Self> {
        let mut fact = EvalFact::new(family, EvalLane::Capture, observed_at_ms, source_key).ok()?;
        fact.envelope = context.envelope;
        Some(Self {
            fact,
            workspace_id: context.workspace_id,
            provider_generation_digest: context.provider_generation_digest,
            config: context
                .config
                .and_then(|config| serde_json::to_value(config).ok()),
            finding_path: None,
        })
    }

    pub fn dim(&mut self, name: &'static str, value: &str) {
        let spec = self
            .fact
            .family
            .spec()
            .dims
            .iter()
            .find(|(key, _)| *key == name);
        let value = match spec {
            Some((_, DimSpec::Closed(allowed))) if !allowed.contains(&value) => "other",
            Some((_, DimSpec::Token48)) if !super::super::is_token48(value) => "other",
            _ => value,
        };
        self.fact.dims.insert(name.to_owned(), json!(value));
    }

    pub fn boolean(&mut self, name: &'static str, value: bool) {
        self.fact.dims.insert(name.to_owned(), json!(value));
    }

    pub fn measure(&mut self, name: &'static str, value: Option<i64>) {
        if let Some(value) = value {
            self.fact.measures.insert(name.to_owned(), value);
        }
    }

    pub fn finding_path(&mut self, path: Option<&str>) {
        self.finding_path = path.and_then(present);
    }

    #[cfg(feature = "test-support")]
    pub fn as_fact(&self) -> &EvalFact {
        &self.fact
    }

    pub fn emit(self) {
        if let Some(capture) = super::CAPTURE.get() {
            capture.emit_observation(self);
        }
    }
}

pub fn mcp_call(fact: &ExperimentMcpCallFact, mut context: SessionContext) -> Option<Observation> {
    context.envelope.session_created_at_ms = Some(fact.session_created_at_ms)
        .filter(|&ms| ms > 0)
        .or(context.envelope.session_created_at_ms);
    let mut observation = Observation::new(
        Family::McpCall,
        fact.occurred_at_ms,
        &(fact.producer_kind.as_str(), &fact.event_id),
        context,
    )?;
    observation.dim("server", fact.server.as_str());
    observation.dim("tool_name", &fact.tool_name);
    observation.dim("mode", fact.mode.as_str());
    observation.dim("inner_op", normalize_inner_op(&fact.inner_op));
    observation.dim("status", fact.status.as_str());
    if let Some(raw) = fact.error_code.as_deref()
        && let Some(code) = normalize_error_code(Some(raw))
    {
        let code = if code == "unclassified" && raw != "unclassified" {
            "other"
        } else {
            code
        };
        observation.dim("error_code", code);
    }
    observation.boolean("repeat_help", fact.is_repeat_help);
    observation.boolean("paginated", fact.is_paginated);
    observation.dim("producer_kind", fact.producer_kind.as_str());
    observation.measure("bytes", Some(fact.response_bytes));
    observation.measure("duration_ms", Some(fact.duration_ms));
    Some(observation)
}

pub fn count(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub fn prompt_footprint(meta: &SessionMeta, component: &str, bytes: usize) {
    prompt_footprint_for(
        &meta.id,
        || SessionContext::from_meta(meta),
        component,
        bytes,
    );
}

pub fn prompt_footprint_for(
    session: &str,
    context: impl FnOnce() -> SessionContext,
    component: &str,
    bytes: usize,
) {
    if !super::enabled() {
        return;
    }
    let now = now_ms();
    if let Some(mut observation) = Observation::new(
        Family::PromptFootprint,
        now,
        &(session, component, now),
        context(),
    ) {
        observation.dim("component", component);
        observation.measure("bytes", Some(i64::try_from(bytes).unwrap_or(i64::MAX)));
        observation.emit();
    }
}

pub fn cache_event(
    context: SessionContext,
    kind: &str,
    event_id: Option<&(impl Serialize + ?Sized)>,
    outcome: &str,
    tokens: Option<u64>,
    idle_ms: Option<u64>,
) {
    let now = now_ms();
    let Some(session_id) = context.envelope.session_id.clone() else {
        return;
    };
    let observation = match event_id {
        Some(id) => Observation::new(Family::CacheEvent, now, &(session_id, kind, id), context),
        None => Observation::new(Family::CacheEvent, now, &(session_id, kind, now), context),
    };
    if let Some(mut observation) = observation {
        observation.dim("kind", kind);
        observation.dim("outcome", outcome);
        observation.measure("tokens", tokens.map(count));
        observation.measure("idle_ms", idle_ms.map(count));
        observation.emit();
    }
}

pub fn post_edit(
    context: SessionContext,
    stage: &str,
    event_id: Option<&(impl Serialize + ?Sized)>,
    outcome: &str,
    delay_ms: Option<i64>,
    diagnostics: Option<i64>,
) {
    let now = now_ms();
    let Some(session_id) = context.envelope.session_id.clone() else {
        return;
    };
    let observation = match event_id {
        Some(id) => Observation::new(Family::PostEdit, now, &(session_id, stage, id), context),
        None => Observation::new(Family::PostEdit, now, &(session_id, stage, now), context),
    };
    if let Some(mut observation) = observation {
        observation.dim("stage", stage);
        observation.dim("outcome", outcome);
        observation.measure("delay_ms", delay_ms);
        observation.measure("diagnostics", diagnostics);
        observation.emit();
    }
}

pub fn capability_refused(meta: &SessionMeta, capability: &str) {
    if !super::enabled() {
        return;
    }
    let now = now_ms();
    if let Some(mut observation) = Observation::new(
        Family::Capability,
        now,
        &(&meta.id, capability, now),
        SessionContext::from_meta(meta),
    ) {
        observation.dim("capability", capability);
        observation.dim("outcome", "refused");
        observation.measure("count", Some(1));
        observation.emit();
    }
}

pub fn purpose_name(purpose: Purpose) -> &'static str {
    match purpose {
        Purpose::Review => "review",
        Purpose::DesignReview => "design_review",
        Purpose::Analysis => "analysis",
        Purpose::ImageGenerate => "image_generate",
        Purpose::ImageEdit => "image_edit",
    }
}

#[derive(Default)]
pub struct Delegation<'a> {
    pub purpose: Option<Purpose>,
    pub preset: Option<&'a str>,
    pub risk: Option<&'a str>,
    pub state: Option<&'a str>,
    pub error_code: Option<&'a str>,
    pub verdict: Option<&'a str>,
    pub total_tokens: Option<u64>,
    pub uncached_input: Option<u64>,
    pub output: Option<u64>,
    pub wall_ms: Option<i64>,
    pub findings: Option<usize>,
}

impl Delegation<'_> {
    pub fn observe(
        self,
        event: &str,
        id: Option<&(impl Serialize + ?Sized)>,
        observed_at_ms: i64,
        context: SessionContext,
    ) -> Option<Observation> {
        let mut observation = if let Some(id) = id {
            Observation::new(Family::Delegation, observed_at_ms, &(id, event), context)
        } else {
            let session = context.envelope.session_id.clone()?;
            Observation::new(
                Family::Delegation,
                observed_at_ms,
                &(session, event, observed_at_ms),
                context,
            )
        }?;
        observation.dim("event", event);
        observation.dim("purpose", self.purpose.map_or("delegation", purpose_name));
        for (key, value) in [
            ("preset", self.preset),
            ("risk", self.risk),
            ("state", self.state),
            ("error_code", self.error_code),
            ("verdict", self.verdict),
        ] {
            if let Some(value) = value {
                observation.dim(key, value);
            }
        }
        observation.measure("total_tokens", self.total_tokens.map(count));
        observation.measure("uncached_input", self.uncached_input.map(count));
        observation.measure("output", self.output.map(count));
        observation.measure("wall_ms", self.wall_ms);
        observation.measure("findings", self.findings.map(|n| count(n as u64)));
        Some(observation)
    }
}
