//! Advisory resolution. No live selection or admission is performed here.
use super::super::coordinator::risk_profile::{ProfileInspection, Status};
use super::{routing, skills};
use crate::machine_protocol::execution::{Category, Class};
use crate::managed_calls::{Purpose, review::RoutingMetadata};
use crate::server::agent_tools::{self, CallsPolicy};
use crate::store::preferences::skills::{DelegationSkillConfig, SkillsPreferences};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::sync::LazyLock;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub role: String,
    pub risk: Option<String>,
    pub category: Option<Category>,
    pub reason: Option<String>,
    pub root: Option<String>,
    pub workspace: Option<String>,
    pub base: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub traits: Vec<String>,
    pub provider: Option<String>,
    pub preset: Option<String>,
    pub complexity: Option<String>,
    pub child_session_id: Option<String>,
    pub escalated_from: Option<String>,
    pub escalation_trigger: Option<String>,
}

impl Intent {
    pub fn validate(&self) -> Result<(), &'static str> {
        RoutingMetadata {
            role: Some(self.role.clone()),
            category: self.category.map(|c| {
                serde_json::to_value(c)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            }),
            paths: Some(self.paths.clone()),
            traits: Some(self.traits.clone()),
            escalated_from: self.escalated_from.clone(),
            escalation_trigger: self.escalation_trigger.clone(),
        }
        .validate(self.risk.as_deref(), self.reason.as_deref())?;
        if self
            .root
            .as_deref()
            .is_some_and(|r| r == "/" || !crate::managed_calls::absolute_root(r))
            || self
                .base
                .as_deref()
                .is_some_and(|b| !crate::managed_calls::review::valid_base(b))
            || self
                .complexity
                .as_deref()
                .is_some_and(|c| !matches!(c, "simple" | "standard" | "complex"))
        {
            return Err("invalid routing intent");
        }
        Ok(())
    }

    pub fn delegation(&self) -> bool {
        matches!(
            self.role.as_str(),
            "implementer" | "explorer" | "ui-designer"
        )
    }

    fn review(&self) -> bool {
        matches!(self.role.as_str(), "reviewer" | "design-reviewer")
    }

    fn purpose(&self) -> Purpose {
        match self.role.as_str() {
            "reviewer" => Purpose::Review,
            "design-reviewer" => Purpose::DesignReview,
            _ => Purpose::Analysis,
        }
    }
}

pub(in crate::server::managed_calls) fn call_intent(
    request: &crate::managed_calls::Request,
    requested: &str,
    preset: Option<&str>,
) -> Value {
    use crate::managed_calls::Conversation;
    let labels = &request.labels;
    let role = match request.purpose {
        Purpose::Review => "reviewer",
        Purpose::DesignReview => "design-reviewer",
        Purpose::Analysis if !request.context.sessions.is_empty() => "context-asker",
        _ => "analyst",
    };
    let child = match &request.conversation {
        Conversation::Continue { child_session_id } => Some(child_session_id),
        _ => None,
    };
    let mut paths = request.context.files.clone();
    paths.extend(request.routing.iter().flat_map(|p| p.paths.iter().cloned()));
    paths.sort();
    paths.dedup();
    json!({
        "role":labels.get("route_role").map_or(role,String::as_str),
        "risk":labels.get("review_class").or_else(|| labels.get("review_risk")),
        "category":labels.get("review_category"),"reason":labels.get("selection_reason"),
        "root":request.context.root,"base":labels.get("review_base"),
        "paths":paths,
        "traits":labels.get("route_traits").map_or_else(Vec::new,|t| t.split(',').map(str::to_owned).collect()),
        "provider":requested,"preset":preset,"child_session_id":child,
        "escalated_from":labels.get("escalated_from"),"escalation_trigger":labels.get("escalation_trigger")
    })
}

pub(in crate::server::managed_calls) struct Provider {
    pub id: String,
    pub presets: Value,
    pub quota: Option<(Value, i64)>,
    pub generation: Value,
    /// False when the Provider's Account is owner-started only
    /// (`agent_initiated_use = deny`): never a candidate of an agent's call.
    pub agent_initiated: bool,
}

pub(in crate::server::managed_calls) struct Context<'a> {
    pub policy: &'a CallsPolicy,
    pub skills: &'a SkillsPreferences,
    pub caller_provider: &'a str,
    pub caller_configuration: Option<&'a Value>,
    pub profile: &'a ProfileInspection,
    pub providers: &'a [Provider],
    pub continuation: Option<(&'a str, &'a str)>,
    pub owner_astra: bool,
    pub owner_fable: bool,
    pub previous: Option<&'a Value>,
}

static FACTS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../../models/models.json")).expect("model facts")
});
pub fn revision() -> String {
    let mut hash = Sha256::new();
    hash.update(include_bytes!("../../../../../../models/routing.json"));
    hash.update(include_bytes!("../../../../../../models/models.json"));
    for role in [
        "reviewer",
        "design-reviewer",
        "analyst",
        "context-asker",
        "implementer",
        "explorer",
        "ui-designer",
    ] {
        hash.update(
            crate::server::model_catalog::topic_help(&format!("models.agents.{role}"))
                .unwrap()
                .to_string(),
        );
    }
    format!("{:x}", hash.finalize())[..16].to_owned()
}

/// The class, its traits and whether the caller itself declared it critical
/// (risk high/critical with a category and a non-empty reason).
fn effective_class(intent: &Intent, profile: &ProfileInspection) -> (Class, Vec<String>, bool) {
    let declared = match intent.risk.as_deref() {
        Some("critical" | "high")
            if intent.category.is_some()
                && intent
                    .reason
                    .as_deref()
                    .is_some_and(|r| !r.trim().is_empty()) =>
        {
            Class::Critical
        }
        Some("elevated" | "high" | "critical") => Class::Elevated,
        _ => Class::Routine,
    };
    let mut paths = intent.paths.clone();
    paths.extend(profile.changed_paths.iter().cloned());
    let (class, _, mut traits) = profile.classify(&paths);
    traits.extend(intent.traits.iter().cloned());
    traits.sort();
    traits.dedup();
    let floor = if profile.status == Status::Invalid || profile.truncated {
        Class::Elevated
    } else {
        Class::Routine
    };
    (
        declared.max(class.unwrap_or(Class::Routine)).max(floor),
        traits,
        declared == Class::Critical,
    )
}

/// The class a Provider's rows are chosen by. Codex reaches its critical row
/// (GPT-6.3-Astra High) only from a declared critical risk; a class raised
/// only by risk-profile paths is capped at elevated for Codex. Every other
/// Provider keeps the effective class.
fn provider_class(provider: &str, class: Class, declared_critical: bool) -> Class {
    if provider == "codex" && class == Class::Critical && !declared_critical {
        Class::Elevated
    } else {
        class
    }
}

fn profile_status(profile: &ProfileInspection) -> &'static str {
    match profile.status {
        Status::Present => "present",
        Status::Absent => "absent",
        Status::Invalid => "invalid",
        Status::Unavailable => "unavailable",
    }
}

fn facts_allow(provider: &str, preset: &Value, card: &Value, traits: &[String]) -> bool {
    let model = routing::model(preset).unwrap_or_default();
    let key = format!("{provider}/{}", preset["id"].as_str().unwrap_or_default());
    let model = FACTS["aliases"][&key].as_str().unwrap_or(model);
    let fact = &FACTS["models"][model];
    !fact.is_null()
        && card["requires"].as_array().is_some_and(|r| {
            r.iter()
                .all(|requirement| requirement.as_str().is_some_and(|r| fact[r] == true))
        })
        && !card["avoid"].as_array().into_iter().flatten().any(|rule| {
            if rule["trait"]
                .as_str()
                .is_some_and(|t| !traits.iter().any(|v| v == t))
            {
                return false;
            }
            rule["vendor"].as_str().is_some_and(|v| fact["vendor"] == v)
                || rule["behaviour"].as_str().is_some_and(|b| {
                    fact["behaviours"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|v| v["id"] == b)
                })
        })
}

fn owner_allows(ctx: &Context<'_>, intent: &Intent, provider: &str, preset: &Value) -> bool {
    match routing::model(preset).and_then(super::family) {
        Some("astra")
            if crate::server::codex_models::restricted_effort(
                routing::model(preset).unwrap_or_default(),
                routing::effort(preset),
            ) =>
        {
            ctx.owner_astra
        }
        Some("fable") => ctx.owner_fable,
        _ => {
            if ctx.policy.targets.iter().any(|target| {
                target.agent == provider && target.preset.as_deref() == preset["id"].as_str()
            }) && !intent.delegation()
            {
                return true;
            }
            let matches = |row: &crate::store::preferences::skills::Candidate| {
                routing::model(preset)
                    .and_then(routing::analysis_family)
                    .is_some_and(|family| row.matches(provider, family, routing::effort(preset)))
            };
            if intent.delegation() {
                ctx.skills
                    .delegation
                    .as_ref()
                    .is_some_and(|config| delegation_rows(intent, config).iter().any(matches))
            } else {
                ctx.skills.review.as_ref().is_some_and(|config| {
                    match intent.purpose() {
                        Purpose::Analysis => &config.tiers.analysis,
                        Purpose::DesignReview => &config.tiers.design,
                        _ if intent.risk.as_deref() == Some("critical") => &config.tiers.high,
                        _ => &config.tiers.routine,
                    }
                    .iter()
                    .any(matches)
                })
            }
        }
    }
}

fn automatic_allowed(preset: &Value) -> bool {
    let model = routing::model(preset).unwrap_or_default();
    match super::family(model) {
        Some("astra") => {
            !crate::server::codex_models::restricted_effort(model, routing::effort(preset))
        }
        Some("fable") => false,
        _ => true,
    }
}

fn binding(provider: &Provider, preset: &Value) -> Value {
    let key = format!(
        "{}/{}",
        provider.id,
        preset["id"].as_str().unwrap_or_default()
    );
    json!({"provider":provider.id,"preset":preset["id"],"model":FACTS["aliases"][&key].as_str().or_else(|| routing::model(preset)),
        "effort":routing::effort(preset)})
}

pub(in crate::server::managed_calls) fn live_binding(
    state: &crate::server::AppState,
    mut live: Value,
    generation: Option<(&str, &str)>,
) -> Value {
    if let Some((provider, preset)) = live["provider"].as_str().zip(live["preset"].as_str()) {
        let values = crate::server::agent_tools::presets_on(state, provider, generation);
        if let Some(p) = values
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"] == preset)
        {
            let entry = Provider {
                id: provider.to_owned(),
                presets: Value::Null,
                quota: None,
                generation: Value::Null,
                agent_initiated: true,
            };
            let resolved = binding(&entry, p);
            live["model"] = resolved["model"].clone();
            live["effort"] = resolved["effort"].clone();
        }
    }
    live
}

fn targets(
    intent: &Intent,
    ctx: &Context<'_>,
) -> Result<Vec<agent_tools::CallTarget>, &'static str> {
    let requested = intent.provider.as_deref().unwrap_or("auto");
    if intent.delegation() {
        let config = ctx.skills.delegation.clone().unwrap_or_default();
        let rows = delegation_rows(intent, &config);
        let mut ids = vec![];
        if requested != "auto" {
            ids.push(requested.to_owned());
        } else {
            for row in rows {
                if !ids.contains(&row.provider) {
                    ids.push(row.provider.clone());
                }
            }
        }
        return Ok(ids
            .into_iter()
            .map(|agent| agent_tools::CallTarget {
                agent,
                preset: None,
                options: None,
            })
            .collect());
    }
    if ctx
        .continuation
        .is_some_and(|(provider, _)| requested != "auto" && requested != provider)
    {
        return Err("conversation_unavailable");
    }
    let requested = ctx.continuation.map_or(requested, |(provider, _)| provider);
    if agent_tools::context_only(requested) && ctx.policy.enabled {
        return Ok(vec![
            ctx.policy
                .targets
                .iter()
                .find(|t| t.agent == requested)
                .cloned()
                .unwrap_or_else(|| agent_tools::CallTarget {
                    agent: requested.to_owned(),
                    preset: None,
                    options: None,
                }),
        ]);
    }
    match agent_tools::choose(
        ctx.policy,
        ctx.caller_provider,
        requested,
        if intent.role == "context-asker" {
            agent_tools::OwnFamily::Always
        } else {
            agent_tools::OwnFamily::Listed
        },
    ) {
        agent_tools::Choice::Candidates { targets, .. } => Ok(targets),
        agent_tools::Choice::Refused(code) | agent_tools::Choice::Closed(code) => Err(code),
    }
}

fn delegation_rows<'a>(
    intent: &Intent,
    config: &'a DelegationSkillConfig,
) -> &'a [crate::store::preferences::skills::Candidate] {
    match intent.complexity.as_deref() {
        Some("simple") => &config.executors.simple,
        Some("complex") => &config.executors.complex,
        _ => &config.executors.standard,
    }
}

fn pool(
    intent: &Intent,
    ctx: &Context<'_>,
    provider: &Provider,
    traits: &[String],
    explicit: bool,
) -> Vec<Value> {
    let card = crate::server::model_catalog::topic_help(&format!("models.agents.{}", intent.role))
        .unwrap_or_default();
    let review_config = ctx.skills.review.clone().unwrap_or_default();
    let relaxed = super::relaxed_first_party_provider(&provider.id);
    let explicit_override = explicit && relaxed;
    let fresh = ctx.continuation.is_none();
    let candidates = if intent.review() && fresh && !explicit_override {
        super::reviewers(&provider.presets, &provider.id, &ctx.policy.review)
    } else {
        provider.presets.as_array().cloned().unwrap_or_default()
    };
    let mut eligible: Vec<_> = candidates
        .into_iter()
        .filter(|p| {
            let model = routing::model(p);
            if fresh
                && provider.id == "codex"
                && crate::server::codex_models::retired_choice(
                    p["id"].as_str().unwrap_or_default(),
                    p.get("values"),
                )
            {
                return false;
            }
            (!fresh || facts_allow(&provider.id, p, &card, traits))
                && super::managed_call_model_allowed(&provider.id, model)
                && (!explicit_override
                    || !fresh
                    || !intent.review()
                    || super::reviewer_family_allowed(&provider.id, model))
        })
        .collect();
    if fresh
        && !explicit_override
        && !intent.delegation()
        && if intent.review() {
            !relaxed
        } else {
            review_config.avoid_same_family
        }
    {
        let same = agent_tools::same_family(&provider.id, ctx.caller_provider);
        let avoid = |p: &Value| {
            if intent.review() {
                super::same_model(
                    same,
                    super::caller_family(ctx.caller_configuration),
                    routing::model(p).and_then(super::family),
                )
            } else {
                super::same_model(
                    same,
                    skills::analysis_caller_family(ctx.caller_configuration),
                    routing::model(p).and_then(routing::analysis_family),
                )
            }
        };
        if !relaxed || eligible.iter().any(|p| !avoid(p) && automatic_allowed(p)) {
            eligible.retain(|p| !avoid(p));
        }
    }
    eligible
}

fn candidates(
    intent: &Intent,
    ctx: &Context<'_>,
    provider: &Provider,
    class: Class,
    traits: &[String],
    named: Option<&str>,
) -> (Vec<Value>, Option<usize>, bool) {
    let config = ctx.skills.review.clone().unwrap_or_default();
    let quota = provider.quota.as_ref().map(|(q, now)| (q, *now));
    let remaining = routing::fresh_remaining_percent(&provider.id, quota);
    let floor = if intent.delegation() {
        ctx.skills
            .delegation
            .clone()
            .unwrap_or_default()
            .quota_min_remaining_percent
    } else {
        1
    };
    if ctx.continuation.is_none() && remaining.is_some_and(|r| r < f64::from(floor)) {
        return (vec![], None, false);
    }
    let pool = pool(intent, ctx, provider, traits, named.is_some());
    let mut rows = routing::shadow_rows(
        &provider.id,
        &intent.role,
        class,
        &pool,
        named.is_some() || ctx.previous.is_some(),
    );
    let (ranked, priority) = skills::review_order(
        &json!(pool),
        &provider.id,
        &ctx.policy.review,
        &config,
        skills::Tier {
            purpose: intent.purpose(),
            high: class == Class::Critical,
        },
        (false, None),
        quota,
    );
    if intent.review()
        && class != Class::Critical
        && remaining.is_some_and(|r| r < f64::from(config.quota_conserve_threshold_percent))
        && ranked.automatic
        && let Some(p) = ranked.list.first()
        && routing::shadow_rows(&provider.id, &intent.role, class, &pool, true)
            .iter()
            .any(|r| r["id"] == p["id"])
    {
        rows.retain(|r| r["id"] != p["id"]);
        rows.insert(0, p.clone());
    }
    let mut outside = false;
    if let Some(named) = named {
        let exact = pool.iter().find(|p| p["id"] == named);
        if let Some(p) = exact {
            let authorized = super::relaxed_first_party_provider(&provider.id)
                || owner_allows(ctx, intent, &provider.id, p);
            // A continued child pinned to a retired model (GPT 6.2) keeps its
            // preset, as live admission does; the table no longer names it.
            let pinned_retired = ctx.continuation.is_some()
                && routing::model(p).is_some_and(crate::server::codex_models::retired_model);
            if (rows.iter().any(|v| v["id"] == named) && automatic_allowed(p))
                || authorized
                || pinned_retired
            {
                rows = vec![p.clone()];
            } else {
                rows.clear();
                outside = true;
            }
        } else {
            rows.clear();
        }
    } else {
        let delegation = ctx.skills.delegation.clone().unwrap_or_default();
        let explicit_only = if intent.delegation() {
            &delegation.explicit_only
        } else {
            &config.explicit_only
        };
        rows.retain(|p| {
            automatic_allowed(p)
                && !(routing::model(p) == Some("gpt-6.3-astra") && routing::effort(p) == "low")
                && !explicit_only.iter().any(|r| {
                    routing::model(p)
                        .and_then(routing::analysis_family)
                        .is_some_and(|family| r.matches(&provider.id, family, routing::effort(p)))
                })
        });
        if intent.delegation() {
            let preferences = delegation_rows(intent, &delegation);
            rows.sort_by_key(|p| {
                preferences
                    .iter()
                    .position(|r| {
                        routing::model(p)
                            .and_then(routing::analysis_family)
                            .is_some_and(|family| {
                                r.matches(&provider.id, family, routing::effort(p))
                            })
                    })
                    .unwrap_or(usize::MAX)
            });
        }
    }
    (rows, priority, outside)
}

fn effort_rank(effort: &str) -> u8 {
    match effort {
        "low" => 1,
        "medium" | "default" => 2,
        "high" => 3,
        "xhigh" => 4,
        "max" => 5,
        "ultra" => 6,
        "persistent" => 7,
        _ => 0,
    }
}

fn escalation_rank(previous: &Value, candidate: &Value) -> Option<(bool, u8)> {
    let family = |binding: &Value| binding["model"].as_str().and_then(routing::analysis_family);
    let prior = effort_rank(previous["effort"].as_str().unwrap_or_default());
    let next = effort_rank(candidate["effort"].as_str().unwrap_or_default());
    if family(previous) != family(candidate) {
        Some((true, 0))
    } else if next > prior {
        Some((false, next))
    } else {
        None
    }
}

type Resolution = Value;

// An explicit Route constraint may select an owner-authorized preset outside
// automatic ranking. Keep the automatic tier for missing-field inheritance.
fn route_candidates(
    intent: &Intent,
    ctx: &Context<'_>,
    provider: &Provider,
    class: Class,
    traits: &[String],
    rows: &mut Vec<Value>,
    request: &Value,
) {
    if request.as_object().is_none_or(serde_json::Map::is_empty) {
        return;
    }
    for p in provider.presets.as_array().into_iter().flatten() {
        let Some(id) = p["id"].as_str() else { continue };
        if rows.iter().any(|v| v["id"] == id)
            || request
                .get("model")
                .is_some_and(|m| m != &p["values"]["model"])
            || request.get("effort").is_some_and(|e| {
                !["reasoning_effort", "effort", "thought_level"]
                    .iter()
                    .any(|k| e == &p["values"][k])
            })
        {
            continue;
        }
        let (explicit, _, _) = candidates(intent, ctx, provider, class, traits, Some(id));
        for mut row in explicit {
            row["explicit_only"] = json!(true);
            rows.push(row)
        }
    }
}

#[cfg(test)]
fn resolve(intent: &Intent, ctx: &Context<'_>) -> Resolution {
    resolve_with_route(intent, ctx, None)
}

/// The same pure function is used by previews and post-admission shadow receipts.
pub(in crate::server::managed_calls) fn resolve_with_route(
    intent: &Intent,
    ctx: &Context<'_>,
    route: Option<(&str, &Value)>,
) -> Resolution {
    let (class, traits, declared_critical) = effective_class(intent, ctx.profile);
    let mut result = json!({"binding":null,"class":class,"why":[],"escalate_to":null,
        "escalate_when":["verify_failed_repeat","blocked","review_conflict","low_confidence"],
        "profile":profile_status(ctx.profile),"input_revisions":{"routing":revision(),"skills":ctx.skills.revision,"tools":crate::managed_calls::canonical_digest(&json!(ctx.policy)),
        "profile":crate::managed_calls::canonical_digest(&json!({"rules":ctx.profile.rules,"changed_paths":ctx.profile.changed_paths,"truncated":ctx.profile.truncated})),
        "providers":ctx.providers.iter().map(|p| (&p.id,&p.generation)).collect::<std::collections::BTreeMap<_,_>>() }});
    let targets = match targets(intent, ctx) {
        Ok(targets) => targets,
        Err(code) => {
            result["refusal"] = json!({"step":"tools","code":code});
            return result;
        }
    };
    if intent.child_session_id.is_some() && ctx.continuation.is_none() {
        result["refusal"] = json!({"step":"continuation","code":"conversation_unavailable"});
        return result;
    }
    let mut choices = vec![];
    let mut outside = false;
    let mut trace = vec![
        json!({"step":"tools","targets":targets.iter().map(|t| &t.agent).collect::<Vec<_>>() }),
        json!({"step":"continuation","locked":ctx.continuation.is_some()}),
        json!({"step":"same_model","review":intent.review()}),
        json!({"step":"class","class":class,"traits":traits}),
    ];
    for (index, target) in targets.iter().enumerate() {
        let Some(provider) = ctx
            .providers
            .iter()
            .find(|p| p.id == target.agent && p.agent_initiated)
        else {
            continue;
        };
        let named = ctx
            .continuation
            .map(|(_, p)| p)
            .or(intent.preset.as_deref())
            .or(target.preset.as_deref());
        // High with a category still classifies as critical. Only an explicit
        // critical declaration selects the automatic Codex critical row.
        let use_critical =
            declared_critical && (named.is_some() || intent.risk.as_deref() == Some("critical"));
        let class_for = provider_class(&provider.id, class, use_critical);
        if class_for != class {
            trace.push(json!({"step":"codex_class_cap","from":class,"to":class_for,
                "hint":"declare risk critical with a category and reason for GPT-6.3-Astra High"}));
        }
        let (mut rows, priority, denied) =
            candidates(intent, ctx, provider, class_for, &traits, named);
        if let Some((id, request)) = route
            && id == provider.id
            && named.is_none()
        {
            route_candidates(
                intent, ctx, provider, class_for, &traits, &mut rows, request,
            );
        }
        outside |= denied;
        trace.push(json!({"step":"candidate_filter","provider":provider.id,"eligible":rows.iter().map(|p| &p["id"]).collect::<Vec<_>>()}));
        for p in rows {
            let priority = if intent.delegation() {
                index
            } else {
                priority.unwrap_or(usize::MAX)
            };
            choices.push((priority, index, provider, p));
        }
    }
    // As in live admission, the caller's own family never outranks another
    // vendor. Delegation follows the owner's executor order instead.
    choices.sort_by_key(|(priority, index, provider, _)| {
        let own =
            !intent.delegation() && agent_tools::same_family(&provider.id, ctx.caller_provider);
        (own, *priority, *index)
    });
    let mut seen = std::collections::HashSet::new();
    choices.retain(|(_, _, p, v)| seen.insert((p.id.clone(), v["id"].to_string())));
    if let Some(previous) = ctx.previous {
        choices.retain(|(_, _, p, v)| escalation_rank(previous, &binding(p, v)).is_some());
        choices.sort_by_key(|(_, _, p, v)| escalation_rank(previous, &binding(p, v)));
    } else if intent.escalated_from.is_some() {
        result["refusal"] = json!({"step":"escalation","code":"route_receipt_unavailable"});
        result["why"] = json!(trace);
        return result;
    }
    trace.push(json!({"step":"provider_order","providers":choices.iter().map(|c| &c.2.id).collect::<Vec<_>>() }));
    result["why"] = json!(trace);
    if let Some((id, _)) = route
        && let Some(runtime) = ctx.providers.iter().find(|p| p.id == id)
    {
        result["runtime_presets"] = runtime.presets.clone();
        result["eligible_bindings"]=Value::Array(choices.iter().filter(|(_,_,p,_)|p.id==id).map(|(priority,index,provider,preset)|json!({
            "priority":priority,"index":index,"provider":provider.id,"preset":preset["id"],
            "generation":provider.generation,"explicit_only":preset["explicit_only"]
        })).collect());
    }
    if let Some((_, _, provider, preset)) = choices.first() {
        result["binding"] = binding(provider, preset);
        if let Some(cost) = routing::TABLE
            .as_ref()
            .map(|t| routing::cost(t, preset))
            .filter(|v| v != "unknown")
        {
            result["estimate"] = cost;
        }
        result["escalate_to"] = choices
            .iter()
            .skip(1)
            .filter_map(|(_, _, p, v)| {
                let candidate = binding(p, v);
                escalation_rank(&result["binding"], &candidate).map(|rank| (rank, candidate))
            })
            .min_by_key(|(rank, _)| *rank)
            .map_or(Value::Null, |(_, candidate)| candidate);
    } else {
        result["refusal"] = json!({"step":"class_candidates","code":if outside {"preset_outside_class"} else {"preset_unavailable"}});
    }
    result
}

pub async fn persist(
    store: &crate::store::Store,
    id: &str,
    parent: &str,
    kind: &str,
    intent: &Value,
    resolution: Value,
    live: Value,
) {
    let receipt = json!({"intent":intent,"shadow":resolution,"live":live});
    if let Err(error) = store.write_route_receipt(id, parent, kind, &receipt).await {
        tracing::warn!(%error, execution_id=id, "route_receipt_failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_protocol::execution::{Profile, ProfileStatus, Response, Rule};

    fn profile() -> ProfileInspection {
        ProfileInspection {
            status: Status::Absent,
            rules: vec![],
            changed_paths: vec![],
            truncated: false,
        }
    }

    fn intent() -> Intent {
        serde_json::from_value(json!({"role":"reviewer","provider":"codex"})).unwrap()
    }

    fn policy() -> CallsPolicy {
        serde_json::from_value(json!({"enabled":true,"targets":[{"agent":"codex"}],"default":"auto","max_concurrent":4})).unwrap()
    }

    fn providers() -> Vec<Provider> {
        vec![Provider {
            id: "codex".into(),
            presets: json!([
                {"id":"astra-6-3-medium","values":{"model":"gpt-6.3-astra","reasoning_effort":"medium"}},
                {"id":"astra-6-3-high","values":{"model":"gpt-6.3-astra","reasoning_effort":"high"}},
                {"id":"astra-6-3-max","values":{"model":"gpt-6.3-astra","reasoning_effort":"max"}},
                {"id":"sol-6-2-max","values":{"model":"gpt-6.2-sol","reasoning_effort":"max"}}
            ]),
            quota: None,
            generation: json!("digest"),
            agent_initiated: true,
        }]
    }

    fn with_context<T>(profile: &ProfileInspection, f: impl FnOnce(Context<'_>) -> T) -> T {
        f(Context {
            policy: &policy(),
            skills: &SkillsPreferences::default(),
            caller_provider: "claude-code",
            caller_configuration: None,
            profile,
            providers: &providers(),
            continuation: None,
            owner_astra: false,
            owner_fable: false,
            previous: None,
        })
    }

    #[test]
    fn quota_percentages_do_not_change_first_party_routing() {
        let now = 1_800_000_000_000_i64;
        for used in [80, 92, 98, 99, 100] {
            let thin = json!({"status":"available","stale":false,"limits":{"rateLimits":{"primary":{"usedPercent":used,"resetsAt":now/1000+60}}}});
            let quota = Some((&thin, now));
            assert_eq!(
                routing::fresh_remaining_percent("other", quota),
                Some(f64::from(100 - used))
            );
            for provider in ["codex", "claude-code", "antigravity"] {
                assert_eq!(routing::fresh_remaining_percent(provider, quota), None);
            }
            let mut providers = providers();
            providers[0].quota = Some((thin, now));
            with_context(&profile(), |ctx| {
                let ctx = Context {
                    providers: &providers,
                    ..ctx
                };
                let mut i = intent();
                for role in ["reviewer", "implementer"] {
                    i.role = role.into();
                    assert_eq!(resolve(&i, &ctx)["binding"]["preset"], "astra-6-3-medium");
                }
            });
        }
    }

    #[test]
    fn routes_exclude_deny_accounts() {
        let mut denied = providers();
        denied[0].agent_initiated = false;
        let profile = profile();
        let (policy, skills) = (policy(), SkillsPreferences::default());
        let context = |providers| Context {
            policy: &policy,
            skills: &skills,
            caller_provider: "claude-code",
            caller_configuration: None,
            profile: &profile,
            providers,
            continuation: None,
            owner_astra: false,
            owner_fable: false,
            previous: None,
        };
        let all = providers();
        let allowed = resolve(&intent(), &context(&all));
        assert!(allowed["binding"].is_object(), "{allowed}");
        // An automatic choice never lands on an owner-started-only Account.
        let mut auto = intent();
        auto.provider = None;
        let result = resolve(&auto, &context(&denied));
        assert!(result["binding"].is_null(), "{result}");
        assert_eq!(result["refusal"]["code"], "preset_unavailable");
        let result = resolve(&intent(), &context(&denied));
        assert!(result["binding"].is_null(), "{result}");
        // Matrix Pi follows the same agent_initiated flag instead of a hardcoded provider block.
        let pi_policy: CallsPolicy = serde_json::from_value(json!({
            "enabled":true,"targets":[{"agent":"matrix-pi-gemini"}],"default":"auto","max_concurrent":4
        }))
        .unwrap();
        let pi_provider = |agent_initiated| {
            vec![Provider {
                id: "matrix-pi-gemini".into(),
                presets: json!([{"id":"gemini-neon-high","values":{"model":"google-ai-ultra/gemini-4-neon","reasoning_effort":"high"}}]),
                quota: None,
                generation: json!("digest"),
                agent_initiated,
            }]
        };
        let pi_intent: Intent = serde_json::from_value(json!({
            "role":"reviewer","provider":"matrix-pi-gemini","preset":"gemini-neon-high"
        }))
        .unwrap();
        let pi_allowed = resolve(
            &pi_intent,
            &Context {
                policy: &pi_policy,
                providers: &pi_provider(true),
                ..context(&all)
            },
        );
        assert!(
            pi_allowed["why"]
                .as_array()
                .unwrap()
                .iter()
                .any(|step| step["step"] == "candidate_filter"
                    && step["provider"] == "matrix-pi-gemini"),
            "{pi_allowed}"
        );
        let pi_denied = resolve(
            &pi_intent,
            &Context {
                policy: &pi_policy,
                providers: &pi_provider(false),
                ..context(&all)
            },
        );
        assert!(pi_denied["binding"].is_null(), "{pi_denied}");
        assert!(
            !pi_denied["why"]
                .as_array()
                .unwrap()
                .iter()
                .any(|step| step["step"] == "candidate_filter"
                    && step["provider"] == "matrix-pi-gemini"),
            "{pi_denied}"
        );
    }

    #[test]
    fn codex_delegation_uses_medium_until_declared_critical() {
        with_context(&profile(), |ctx| {
            let mut i = intent();
            i.role = "implementer".into();
            i.category = Some(Category::BlastRadius);
            i.reason = Some("Incompatible shared contract".into());
            for risk in ["routine", "elevated", "high", "critical"] {
                i.risk = Some(risk.into());
                let expected = if risk == "critical" {
                    "astra-6-3-high"
                } else {
                    "astra-6-3-medium"
                };
                assert_eq!(resolve(&i, &ctx)["binding"]["preset"], expected, "{risk}");
            }
        });
    }

    #[test]
    fn route_override_uses_named_policy_for_nonautomatic_presets() {
        with_context(&profile(), |mut ctx| {
            let i = intent();
            let requested = json!({"model":"gpt-6.3-astra","effort":"max"});
            for allowed in [false, true] {
                ctx.owner_astra = allowed;
                let result = resolve_with_route(&i, &ctx, Some(("codex", &requested)));
                assert!(result["eligible_bindings"].as_array().unwrap().iter().any(
                    |r| r["preset"] == "astra-6-3-max"
                        && r["explicit_only"] == true
                        && r["generation"] == "digest"
                ));
                assert!(result["why"].as_array().unwrap().iter().any(|v| {
                    v["eligible"]
                        .as_array()
                        .is_some_and(|a| a.contains(&json!("astra-6-3-max")))
                }));
            }
        });
    }
    #[test]
    fn above_ceiling_requires_critical_or_owner() {
        with_context(&profile(), |mut ctx| {
            let i = intent();
            let max = &ctx.providers[0].presets[2];
            // The underlying policy is unchanged for use after the exception.
            assert!(!owner_allows(&ctx, &i, "codex", max));
            ctx.owner_astra = true;
            assert!(owner_allows(&ctx, &i, "codex", max));
        });
    }

    #[test]
    fn explicit_efforts_do_not_require_critical_or_owner() {
        with_context(&profile(), |mut ctx| {
            let mut i = intent();
            i.risk = Some("elevated".into());
            i.preset = Some("astra-6-3-high".into());
            assert_eq!(resolve(&i, &ctx)["binding"]["preset"], "astra-6-3-high");
            i.risk = Some("critical".into());
            i.category = Some(Category::BlastRadius);
            i.reason = Some("Incompatible shared contract".into());
            assert_eq!(resolve(&i, &ctx)["binding"]["preset"], "astra-6-3-high");
            i.preset = Some("astra-6-3-max".into());
            assert_eq!(resolve(&i, &ctx)["binding"]["preset"], "astra-6-3-max");
            ctx.owner_astra = true;
            assert_eq!(resolve(&i, &ctx)["binding"]["preset"], "astra-6-3-max");
        });
    }

    #[test]
    fn preview_matches_call_resolution() {
        with_context(&profile(), |ctx| {
            let mut i = intent();
            i.risk = Some("elevated".into());
            let preview = resolve(&i, &ctx);
            let call: crate::managed_calls::Request = serde_json::from_value(json!({
                "schema":1,"request_id":"preview-match","purpose":"review","instruction":"Check changes",
                "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"},
                "labels":{"review_class":"elevated"}
            })).unwrap();
            let admitted_intent =
                serde_json::from_value(call_intent(&call, "codex", None)).unwrap();
            assert_eq!(preview, resolve(&admitted_intent, &ctx));
            assert_eq!(preview["binding"]["preset"], "astra-6-3-medium");
            let mut ctx = ctx;
            ctx.continuation = Some(("codex", "astra-6-3-medium"));
            i.child_session_id = Some("child-review".into());
            assert_eq!(resolve(&i, &ctx)["binding"]["preset"], "astra-6-3-medium");
            ctx.continuation = Some(("codex", "astra-6-3-max"));
            assert_eq!(resolve(&i, &ctx)["binding"]["preset"], "astra-6-3-max");
            // A child pinned to GPT 6.2 keeps its preset, as live admission does.
            ctx.continuation = Some(("codex", "sol-6-2-max"));
            assert_eq!(resolve(&i, &ctx)["binding"]["preset"], "sol-6-2-max");
        });
    }

    #[test]
    fn profile_edit_in_change_uses_stricter() {
        let make = |class, category| Profile {
            schema: 1,
            rules: vec![Rule {
                paths: vec!["src/**".into()],
                class,
                category,
                traits: vec![],
            }],
        };
        let profile = ProfileInspection::from_response(Response::InspectRiskProfile {
            status: ProfileStatus::Present,
            base: Some(make(Class::Critical, Some(Category::BlastRadius))),
            head: Some(make(Class::Routine, None)),
            changed_paths: vec!["src/wire.rs".into()],
            truncated: false,
            error: None,
        });
        with_context(&profile, |ctx| {
            let result = resolve(&intent(), &ctx);
            assert_eq!(result["class"], "critical");
            // Codex caps a path-derived critical class at elevated.
            assert_eq!(result["binding"]["preset"], "astra-6-3-medium");
        });
    }

    #[test]
    fn codex_caps_path_derived_critical_at_elevated() {
        let rule = Profile {
            schema: 1,
            rules: vec![Rule {
                paths: vec!["src/**".into()],
                class: Class::Critical,
                category: Some(Category::BlastRadius),
                traits: vec![],
            }],
        };
        let profile = ProfileInspection::from_response(Response::InspectRiskProfile {
            status: ProfileStatus::Present,
            base: Some(rule.clone()),
            head: Some(rule),
            changed_paths: vec!["src/wire.rs".into()],
            truncated: false,
            error: None,
        });
        let mut providers = providers();
        providers.push(Provider {
            id: "claude-code".into(),
            presets: json!([
                {"id":"opus-high","values":{"model":"opus","effort":"high"}},
                {"id":"opus-max","values":{"model":"opus","effort":"max"}}
            ]),
            quota: None,
            generation: json!("digest"),
            agent_initiated: true,
        });
        let policy: CallsPolicy = serde_json::from_value(json!({"enabled":true,
            "targets":[{"agent":"codex"},{"agent":"claude-code"}],"default":"auto","max_concurrent":4}))
        .unwrap();
        let ctx = Context {
            policy: &policy,
            skills: &SkillsPreferences::default(),
            caller_provider: "antigravity",
            caller_configuration: None,
            profile: &profile,
            providers: &providers,
            continuation: None,
            owner_astra: false,
            owner_fable: false,
            previous: None,
        };
        let mut codex = intent();
        let path_only = resolve(&codex, &ctx);
        assert_eq!(path_only["class"], "critical");
        assert_eq!(path_only["binding"]["preset"], "astra-6-3-medium");
        assert!(
            path_only["why"]
                .as_array()
                .unwrap()
                .iter()
                .any(|step| { step["step"] == "codex_class_cap" && step["to"] == "elevated" })
        );
        // Only a declared critical risk with a category and reason selects High.
        codex.risk = Some("critical".into());
        codex.category = Some(Category::BlastRadius);
        codex.reason = Some("Incompatible shared contract".into());
        assert_eq!(resolve(&codex, &ctx)["binding"]["preset"], "astra-6-3-high");
        codex.risk = Some("high".into());
        let high = resolve(&codex, &ctx);
        assert_eq!(high["class"], "critical");
        assert_eq!(high["binding"]["preset"], "astra-6-3-medium");
        codex.risk = Some("critical".into());
        codex.reason = Some("  ".into());
        assert_eq!(
            resolve(&codex, &ctx)["binding"]["preset"],
            "astra-6-3-medium"
        );
        // Claude keeps the path-derived critical row.
        let mut claude = intent();
        claude.provider = Some("claude-code".into());
        assert_eq!(resolve(&claude, &ctx)["binding"]["preset"], "opus-high");
    }

    #[tokio::test]
    async fn resolution_writes_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", dir.path().into())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let intent = intent();
        let resolution = with_context(&profile(), |ctx| resolve(&intent, &ctx));
        assert!(
            store
                .route_receipt("call-test", "parent")
                .await
                .unwrap()
                .is_none()
        );
        let live = json!({"provider":"codex","preset":"sol-max"});
        persist(
            &store,
            "call-test",
            "parent",
            "call",
            &json!(intent),
            resolution.clone(),
            live.clone(),
        )
        .await;
        persist(
            &store,
            "call-test",
            "parent",
            "call",
            &json!(intent),
            json!(null),
            json!(null),
        )
        .await;
        let receipt = store
            .route_receipt("call-test", "parent")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt["shadow"], resolution);
        assert_eq!(receipt["live"], live);
        assert_eq!(receipt["intent"], json!(intent));
    }

    // The trace gives the eligible input before deduplication and escalation.
    // Use a single provider so eligible_bindings exposes the full ordered list.
    #[test]
    fn calls_vector_rank() {
        let previous = json!({"model":"gpt-6.3-astra","effort":"medium"});
        let requested = json!({"model":"gpt-6.3-astra","effort":"high"});
        for (id, prior) in [("initial", None), ("escalation", Some(&previous))] {
            with_context(&profile(), |ctx| {
                let ctx = Context {
                    previous: prior,
                    ..ctx
                };
                let result = resolve_with_route(&intent(), &ctx, Some(("codex", &requested)));
                let trace = result["why"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["step"] == "candidate_filter")
                    .unwrap();
                let provider = &ctx.providers[0];
                let ids = trace["eligible"].as_array().unwrap();
                assert!(!ids.is_empty());
                let pool:Vec<_>=ids.iter().map(|id|{
                    let preset=provider.presets.as_array().unwrap().iter().find(|p| &p["id"]==id).unwrap();
                    let bound=binding(provider,preset);
                    json!({"provider":provider.id,"preset":id,"target":0,
                        "own":agent_tools::same_family(&provider.id,ctx.caller_provider),
                        "family":routing::analysis_family(bound["model"].as_str().unwrap()).unwrap(),
                        "effort":bound["effort"]})
                }).collect();
                let mut fact = json!({"tag":"rank","pool":pool,"delegation":false});
                if let Some(prev) = prior {
                    fact["previous"] = json!({"family":routing::analysis_family(prev["model"].as_str().unwrap()).unwrap(),
                        "effort":prev["effort"]});
                }
                let index = |v: &Value| {
                    v.get("preset")
                        .map(|preset| ids.iter().position(|id| id == preset).unwrap())
                };
                let order: Vec<_> = result["eligible_bindings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(index)
                    .collect();
                let answer = json!({"tag":"rank","order":order,"binding":index(&result["binding"]),
                    "escalate_to":index(&result["escalate_to"])});
                println!("CALLS_VECTOR {}", json!([id, fact, answer]));
            });
        }
    }
}
