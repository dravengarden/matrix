//! Evidence-driven routing for managed reviews and analyses.
//! Codex runs only GPT-6.3-Astra for new work: Medium by default,
//! including declared high risk, and High only for the critical class. Claude
//! reviews default to Opus High (routine) / Opus Max (high). Fable and Astra
//! efforts above high remain explicit choices.
pub(super) use super::relaxed_first_party_provider;
use crate::core::SessionMeta;
use crate::managed_calls::service::ReviewRoundCounts;
use crate::store::eval_facts::capture::{
    self,
    observations::{Delegation, SessionContext},
};
use crate::store::preferences::skills::ReviewSkillConfig;
use serde_json::{Value, json};

pub(super) mod resolve;
mod rounds;
mod routing;
pub(in crate::server) mod skills;

/// On-demand review policy (`calls.capabilities().review_selection`); the
/// resident call guidance only points here; actual admission limits and choices
/// are projected alongside it.
pub const GUIDANCE: &str = "Use calls.capabilities for effective routing and limits. Skip small mechanical, docs, UI/copy, test-only, exploratory edits unless requested; design_review and implementation review are separate. Routine guidance is 1 round per task and 2 per owner turn, no fix-confirmation loops. risk:'high' needs a concrete reason; aim for at most 3 rounds per task while blocking findings remain. Omit preset for auto routing (Codex: Astra 6.3 Medium, High only for critical, no 6.2). Pending P10, claude-code, codex and antigravity ignore quota percentages and round caps. Explicit presets bypass tier, same_model, Astra and Fable gates. Auto tries other vendors first and your own agent last; prefer independent reviewers. GPT models often over-review and inflate severity: verify independently, fix concrete defects, dismiss speculative/style concerns briefly, verify gates and stop instead of chasing approve. Fence follow-ups to prior blocking fixes. For long calls use notify:true and read calls.result on notice.";

/// The round budgets the checks in `rounds` enforce, for `calls.capabilities()`.
pub fn round_budgets(config: Option<&ReviewSkillConfig>) -> Value {
    json!({
        "routine_per_task": rounds::MAX_ROUTINE_REVIEW_ROUNDS,
        "routine_per_turn": rounds::MAX_ROUTINE_REVIEWS_PER_TURN,
        "high_per_task": skills::high_max(config),
        "total_per_turn": rounds::MAX_TOTAL_REVIEWS_PER_TURN,
    })
}

pub fn managed_call_model_allowed(provider: &str, model: Option<&str>) -> bool {
    !(provider == "antigravity"
        && model.is_some_and(crate::account_controls::is_orchestrator_model))
}

/// Admission ranked presets from the latest Catalog and the session's
/// preferences; the executed generation's values decide the model. That model
/// must be a reviewer family of this Provider (never, say, Luna). Preference
/// order is admission's concern, so a running review is not refused on
/// recovery after a person narrows the list for future calls.
pub(super) fn reviewer_family_allowed(provider: &str, model: Option<&str>) -> bool {
    let families: &[&str] = match provider {
        "codex" => &["astra", "sol"],
        "antigravity" => &["gemini-neon", "gemini-helium", "gemini-hydrogen", "opus"],
        _ => &["opus", "fable"],
    };
    managed_call_model_allowed(provider, model)
        && model
            .and_then(family)
            .is_some_and(|f| families.contains(&f))
}

pub fn family(model: &str) -> Option<&'static str> {
    // Signed presets may carry a context suffix such as `opus[1m]`.
    let model = model.split_once('[').map_or(model, |(base, _)| base);
    if model == "opus" || model.starts_with("claude-opus-") {
        Some("opus")
    } else if model == "fable" || model.starts_with("claude-fable-") {
        Some("fable")
    } else if model.starts_with("gpt-") && model.ends_with("-astra") {
        Some("astra")
    } else if model.starts_with("gpt-") && model.ends_with("-sol") {
        Some("sol")
    } else if model.starts_with("gemini-") && model.ends_with("-neon") {
        Some("gemini-neon")
    } else if model == "gemini-helium"
        || (model.starts_with("gemini-") && model.ends_with("-helium"))
    {
        Some("gemini-helium")
    } else if model.starts_with("gemini-") && model.ends_with("-hydrogen") {
        Some("gemini-hydrogen")
    } else {
        None
    }
}

/// The preset a fresh review runs: the explicit one if its tier admits it,
/// otherwise the tier's automatic choice. `reviewers` is every preset the
/// session's family lists admit, so a known reviewer outside the tier gets
/// its own refusal.
pub fn review_preset(
    choices: &[Value],
    reviewers: &[Value],
    explicit: Option<&str>,
) -> Result<String, &'static str> {
    let named =
        |list: &[Value], id: &str| list.iter().any(|choice| choice["id"].as_str() == Some(id));
    if let Some(id) = explicit {
        if named(choices, id) {
            return Ok(id.to_owned());
        }
        return Err(if named(reviewers, id) {
            "preset_outside_tier"
        } else {
            "review_model_not_allowed"
        });
    }
    choices
        .first()
        .and_then(|choice| choice["id"].as_str())
        .map(str::to_owned)
        .ok_or("preset_unavailable")
}

/// Fresh-review presets for a declared risk: the automatic choice first, then
/// the other presets the tier admits (docs/review-routing.md). A Provider or
/// generation the routing table does not cover keeps the legacy order.
#[cfg(test)]
pub fn candidates(
    presets: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    high_risk: bool,
) -> Vec<Value> {
    ranked(presets, presets, provider, preference, high_risk, None, 0).list
}

/// `candidates` for a caller: `runnable` is the whole generation (coverage),
/// filtered here by the caller's own model, with optional cached quota evidence
/// for dynamic high-risk priority switching.
pub fn candidates_for(
    runnable: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    high_risk: bool,
    (same_vendor, caller): (bool, Option<Option<&str>>),
    quota: Option<(&Value, i64)>,
) -> routing::Ranked {
    let (quota_value, now_ms) = quota.map_or((None, 0), |(q, now)| (Some(q), now));
    let rank = |presets| {
        ranked(
            presets,
            runnable,
            provider,
            preference,
            high_risk,
            quota_value,
            now_ms,
        )
    };
    rank(&reviewable(runnable, provider, same_vendor, caller))
}

fn ranked(
    presets: &Value,
    coverage: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    high_risk: bool,
    quota: Option<&Value>,
    now_ms: i64,
) -> routing::Ranked {
    use super::super::agent_tools::ReviewEffort;
    let policy = if provider == "codex" {
        preference.gpt_effort
    } else {
        preference.claude_effort
    };
    let level = if high_risk {
        routing::Level::High
    } else if policy == ReviewEffort::Standard {
        routing::Level::Economy
    } else {
        routing::Level::Routine
    };
    let pool = legacy(presets, provider, preference, true);
    let coverage = coverage.as_array().map_or(&[][..], Vec::as_slice);
    routing::TABLE
        .as_ref()
        .and_then(|table| routing::order(table, provider, level, &pool, coverage, quota, now_ms))
        .unwrap_or_else(|| {
            let mut list = legacy(presets, provider, preference, high_risk);
            // Codex generations the table no longer names (GPT 6.2) keep the
            // routine strength ceiling, so a continued 6.2 child stays in tier.
            if provider == "codex" && !high_risk {
                list.retain(|preset| {
                    routing::TABLE.as_ref().is_some_and(|table| {
                        routing::within_routine_ceiling(table, provider, preset, coverage)
                    })
                });
            }
            routing::Ranked {
                automatic: !list.is_empty(),
                list,
            }
        })
}

/// What a session's current model is, for excluding it from its reviews:
/// `None` when unknown, `Some(None)` for a known model that is no reviewer
/// family (for example Sonnet), `Some(Some(family))` otherwise.
pub fn caller_family(configuration: Option<&Value>) -> Option<Option<&'static str>> {
    configuration?
        .as_array()?
        .iter()
        .find(|option| option["id"] == "model")?
        .get("currentValue")?
        .as_str()
        .filter(|model| !model.is_empty() && *model != "default")
        .map(family)
}

/// Whether a reviewer of `reviewer` family would review the caller with its
/// own model. Any Provider counts (another vendor's package can run the same
/// model); an unknown caller model conflicts with every same-vendor reviewer.
pub fn same_model(same_vendor: bool, caller: Option<Option<&str>>, reviewer: Option<&str>) -> bool {
    match caller {
        Some(Some(caller)) => reviewer == Some(caller),
        Some(None) => false,
        None => same_vendor,
    }
}

/// Whether a parent's live configuration shows it now runs `reviewer`'s
/// model. An unknown model is no evidence for a fresh review (admission
/// checked it), but a same-vendor continuation was never checked, so there
/// it counts as the same model.
pub fn runs_now(
    configuration: Option<&Value>,
    reviewer: Option<&str>,
    unchecked_same_vendor: bool,
) -> bool {
    match caller_family(configuration) {
        Some(caller) => same_model(false, Some(caller), reviewer),
        None => unchecked_same_vendor,
    }
}

/// Runnable presets without the caller's own model: a review by the same
/// model shares its blind spots.
pub fn exclude_caller_model(
    presets: &Value,
    same_vendor: bool,
    caller: Option<Option<&str>>,
) -> Value {
    Value::Array(
        presets
            .as_array()
            .into_iter()
            .flatten()
            .filter(|preset| {
                let own = preset["values"]["model"].as_str().and_then(family);
                !same_model(same_vendor, caller, own)
            })
            .cloned()
            .collect(),
    )
}

/// What `provider` may review this caller with. A first-party Provider keeps
/// the caller's own model: Auto tries other vendors first, and once it comes
/// to the caller's own the tier's usual reviewer is the better one.
fn reviewable(
    presets: &Value,
    provider: &str,
    same_vendor: bool,
    caller: Option<Option<&str>>,
) -> Value {
    if relaxed_first_party_provider(provider) {
        presets.clone()
    } else {
        exclude_caller_model(presets, same_vendor, caller)
    }
}

/// Whether another vendor's package (Antigravity's Claude Opus) lost its
/// reviewer only to the caller's own model: of the tier's `eligible` choices
/// before that exclusion, the named one runs it, or the tier is now empty
/// although an eligible choice ran it.
fn cross_vendor_same_model(
    eligible: &[Value],
    choices: &[Value],
    explicit: Option<&str>,
    caller: Option<Option<&str>>,
) -> bool {
    let presets = eligible;
    let own = |preset: &Value| {
        same_model(
            false,
            caller,
            preset["values"]["model"].as_str().and_then(family),
        )
    };
    match explicit {
        Some(id) => presets
            .iter()
            .any(|preset| preset["id"].as_str() == Some(id) && own(preset)),
        None => choices.is_empty() && presets.iter().any(own),
    }
}

#[derive(Default)]
pub(super) struct ReviewAdmission<'a> {
    pub config: Option<&'a ReviewSkillConfig>,
    pub parent: Option<&'a SessionMeta>,
    pub call_id: Option<&'a str>,
}

/// A fresh review's preset at admission, or the refusal to return. A high
/// tier needs a reason the caller wrote; the CLI fills an omitted reason
/// with its own default, which is no reason.
#[cfg(test)]
pub fn admit(
    request: &crate::managed_calls::Request,
    presets: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    explicit: Option<&str>,
    (same_vendor, caller): (bool, Option<Option<&str>>),
    quota: Option<(&Value, i64)>,
) -> Result<String, Value> {
    admit_with_config(
        request,
        presets,
        provider,
        preference,
        explicit,
        (same_vendor, caller),
        quota,
        ReviewAdmission::default(),
    )
}

/// Use the same family and signed inventory checks as the pinned runner.
fn explicit_review_override(
    provider: &str,
    runnable: &Value,
    explicit: Option<&str>,
) -> Option<Result<String, &'static str>> {
    let id = explicit.filter(|_| relaxed_first_party_provider(provider))?;
    let preset = runnable
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"] == id);
    Some(match preset {
        Some(p) if reviewer_family_allowed(provider, routing::model(p)) => Ok(id.to_owned()),
        _ => Err("review_model_not_allowed"),
    })
}

fn review_quota_mode(
    provider: &str,
    high_risk: bool,
    quota: Option<(&Value, i64)>,
) -> &'static str {
    high_risk
        .then(|| {
            let (q, now) = quota.map_or((None, 0), |(q, now)| (Some(q), now));
            routing::TABLE
                .as_ref()
                .and_then(|table| routing::high_quota_assessment(table, provider, q, now))
                .map(|a| a.mode)
        })
        .flatten()
        .unwrap_or("none")
}

#[allow(clippy::too_many_arguments)] // Config augments the existing immutable route inputs.
pub(super) fn admit_with_config(
    request: &crate::managed_calls::Request,
    presets: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    explicit: Option<&str>,
    (same_vendor, caller): (bool, Option<Option<&str>>),
    quota: Option<(&Value, i64)>,
    admission: ReviewAdmission<'_>,
) -> Result<String, Value> {
    let config = admission.config;
    let runnable = presets;
    let presets = &reviewable(runnable, provider, same_vendor, caller);
    let risk = request
        .labels
        .get(crate::managed_calls::review::RISK)
        .map_or("undeclared", String::as_str);
    let high_risk = risk == "high";
    let quota_mode = review_quota_mode(provider, high_risk, quota);
    let decided = |outcome: &str, preset: Option<&str>| {
        if let Some(parent) = admission.parent {
            emit_routed(
                parent,
                admission.call_id,
                request,
                provider,
                preset.or(explicit),
                outcome,
            );
        }
        // Journal-retained (not evidence-only): routing is low volume and its
        // refusals leave no ledger row, so this is their only record.
        tracing::info!(
            event_name = signal_codes::SignalCode::CowboyReviewRouted.as_str(),
            request_id = %request.request_id,
            purpose = ?request.purpose,
            provider,
            same_vendor,
            risk,
            quota_mode,
            explicit_preset = explicit.unwrap_or(""),
            preset = preset.unwrap_or(""),
            outcome,
            "review routed"
        );
    };
    let refuse = |code: &str, hint: String| {
        decided(code, None);
        let mut refused = super::coordinator::error(code, "not_submitted");
        if !hint.is_empty() {
            refused["error"]["hint"] = json!(hint);
        }
        refused
    };
    if high_risk && missing_reason(request) {
        return Err(refuse(
            "risk_reason_required",
            "risk:'high' needs a reason naming the risk (for example persistence, permissions or a risk area in the review root's guidance)".into(),
        ));
    }
    if let Some(result) = explicit_review_override(provider, runnable, explicit) {
        let preset = result.map_err(|code| refuse(code, String::new()))?;
        decided("explicit", Some(&preset));
        return Ok(preset);
    }
    let tier_candidates = |caller| {
        if let Some(config) = config {
            skills::review_order(
                runnable,
                provider,
                preference,
                config,
                skills::Tier::of(request),
                caller,
                quota,
            )
            .0
        } else {
            candidates_for(runnable, provider, preference, high_risk, caller, quota)
        }
    };
    let tier = tier_candidates((same_vendor, caller));
    let choices = tier.list;
    let all = reviewers(presets, provider, preference);
    let unnamed = explicit.is_none() && !tier.automatic;
    if !relaxed_first_party_provider(provider)
        && same_vendor
        && (all.is_empty() || choices.is_empty() || unnamed)
    {
        return Err(refuse(
            "same_model",
            "a review never runs the caller's own model and this tier has no other model of this vendor; use another vendor's reviewer, or declare risk:'high' with a reason to name a stronger model of this vendor".into(),
        ));
    }
    // The tier before the caller-model exclusion (a known non-reviewer
    // caller excludes nothing).
    let eligible = tier_candidates((false, Some(None)));
    // Unnamed, the exclusion may also remove only the tier's automatic choice.
    let lost_automatic = explicit.is_none() && eligible.automatic && !tier.automatic;
    // Named, the exclusion removed that preset from the provider's reviewer
    // pool; unnamed, it removed only the tier's automatic choice (an empty
    // explicit-only tier is no evidence).
    let lost = match explicit {
        Some(_) => {
            let all_runnable = reviewers(runnable, provider, preference);
            cross_vendor_same_model(&all_runnable, &choices, explicit, caller)
        }
        None => lost_automatic && cross_vendor_same_model(&eligible.list, &[], None, caller),
    };
    if lost {
        let hint = if same_vendor {
            "a review never runs the caller's own model; omit preset or name another model of this vendor"
        } else {
            "a review never runs the caller's own model, even through another vendor's package"
        };
        return Err(refuse("same_model", hint.into()));
    }
    if unnamed {
        return Err(refuse("preset_unavailable", String::new()));
    }
    let preset = review_preset(&choices, &all, explicit).map_err(|code| {
        let hint = if code == "preset_outside_tier" {
            let automatic = choices
                .first()
                .and_then(|choice| choice["id"].as_str())
                .unwrap_or("none");
            format!("this preset is stronger than a routine review needs; omit preset (automatic: {automatic}), name a cheaper one, or declare risk:'high' with a reason")
        } else {
            String::new()
        };
        refuse(code, hint)
    })?;
    decided(
        if explicit.is_some() {
            "explicit"
        } else {
            "automatic"
        },
        Some(&preset),
    );
    Ok(preset)
}

/// Enforce tier-aware and owner-turn review round budgets for a fresh review.
#[cfg(test)]
pub fn check_fresh_rounds(
    request: &crate::managed_calls::Request,
    provider: &str,
    same_vendor: bool,
    explicit: Option<&str>,
    counts: ReviewRoundCounts,
) -> Result<(), Value> {
    check_fresh_rounds_with_config(
        request,
        provider,
        same_vendor,
        explicit,
        counts,
        ReviewAdmission::default(),
    )
}

pub(super) fn check_fresh_rounds_with_config(
    request: &crate::managed_calls::Request,
    provider: &str,
    same_vendor: bool,
    explicit: Option<&str>,
    counts: ReviewRoundCounts,
    admission: ReviewAdmission<'_>,
) -> Result<(), Value> {
    if relaxed_first_party_provider(provider) {
        return Ok(());
    }
    let config = admission.config;
    let risk = request
        .labels
        .get(crate::managed_calls::review::RISK)
        .map_or("undeclared", String::as_str);
    let high_risk = risk == "high";
    let has_task = request
        .labels
        .contains_key(crate::managed_calls::review::TASK);
    let Err(hint) =
        skills::check_rounds(request.purpose, high_risk, has_task, false, counts, config)
    else {
        return Ok(());
    };
    let rounds = rounds::logged_rounds(has_task, false, counts);
    if let Some(parent) = admission.parent {
        emit_routed(
            parent,
            None,
            request,
            provider,
            explicit,
            "review_rounds_exhausted",
        );
    }
    tracing::info!(
        event_name = signal_codes::SignalCode::CowboyReviewRouted.as_str(),
        request_id = %request.request_id,
        purpose = ?request.purpose,
        provider,
        same_vendor,
        risk,
        explicit_preset = explicit.unwrap_or(""),
        preset = "",
        rounds,
        outcome = "review_rounds_exhausted",
        "review routed"
    );
    let mut refused = super::coordinator::error("review_rounds_exhausted", "not_submitted");
    refused["error"]["hint"] = json!(hint);
    Err(refused)
}

/// A continued review keeps its child's preset, subject to tier-aware round
/// budgets (routine: 1 round per turn; high-risk: up to 3 rounds while
/// critical/high findings remain) and tier strength checks.
#[cfg(test)]
pub fn admit_continuation(
    request: &crate::managed_calls::Request,
    presets: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    (child_preset, has_task, counts): (Option<&str>, bool, ReviewRoundCounts),
    same_vendor: bool,
) -> Result<(), Value> {
    admit_continuation_with_config(
        request,
        presets,
        provider,
        preference,
        (child_preset, has_task, counts),
        same_vendor,
        ReviewAdmission::default(),
    )
}

pub(super) fn admit_continuation_with_config(
    request: &crate::managed_calls::Request,
    presets: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    (child_preset, has_task, counts): (Option<&str>, bool, ReviewRoundCounts),
    same_vendor: bool,
    admission: ReviewAdmission<'_>,
) -> Result<(), Value> {
    let config = admission.config;
    let risk = request
        .labels
        .get(crate::managed_calls::review::RISK)
        .map_or("undeclared", String::as_str);
    let high_risk = risk == "high";
    let rounds = rounds::logged_rounds(has_task, true, counts);
    let decided = |outcome: &str| {
        if let Some(parent) = admission.parent {
            emit_routed(
                parent,
                admission.call_id,
                request,
                provider,
                child_preset,
                outcome,
            );
        }
        tracing::info!(
            event_name = signal_codes::SignalCode::CowboyReviewRouted.as_str(),
            request_id = %request.request_id,
            purpose = ?request.purpose,
            provider,
            same_vendor,
            risk,
            explicit_preset = "",
            preset = child_preset.unwrap_or(""),
            rounds,
            outcome,
            "review routed"
        );
    };
    let refuse = |code: &str, hint: String| {
        decided(code);
        let mut refused = super::coordinator::error(code, "not_submitted");
        refused["error"]["hint"] = json!(hint);
        refused
    };
    if !relaxed_first_party_provider(provider)
        && let Err(hint) =
            skills::check_rounds(request.purpose, high_risk, has_task, true, counts, config)
    {
        return Err(refuse("review_rounds_exhausted", hint));
    }
    if high_risk && missing_reason(request) {
        return Err(refuse(
            "risk_reason_required",
            "risk:'high' needs a reason naming the risk (for example persistence, permissions or a risk area in the review root's guidance)".into(),
        ));
    }
    if relaxed_first_party_provider(provider) {
        decided("continued");
        return Ok(());
    }
    // Continuations keep the existing child's preset; configured priority
    // never substitutes another model. The routine strength bound still applies.
    let tier = if let Some(config) = config {
        skills::review_order(
            presets,
            provider,
            preference,
            config,
            skills::Tier::of(request),
            (false, Some(None)),
            None,
        )
        .0
    } else {
        candidates_for(
            presets,
            provider,
            preference,
            high_risk,
            (false, Some(None)),
            None,
        )
    }
    .list;
    let named =
        |list: &[Value], id: &str| list.iter().any(|choice| choice["id"].as_str() == Some(id));
    if let Some(id) = child_preset
        && !named(&tier, id)
        && named(&reviewers(presets, provider, preference), id)
    {
        return Err(refuse(
            "preset_outside_tier",
            format!(
                "this review child runs {id}, stronger than a routine review needs; start a fresh review on {} if the user requested another routine pass, or continue with risk:'high' and a concrete reason while critical/high findings remain",
                tier.first()
                    .and_then(|choice| choice["id"].as_str())
                    .unwrap_or("the routine tier")
            ),
        ));
    }
    decided("continued");
    Ok(())
}

/// A fresh Codex call never starts a retired GPT 6.2 model: an explicit or
/// Tools-pinned preset, or a custom option map, naming one is refused.
/// Continuations keep their child's recorded preset and never reach here.
pub(super) fn refuse_retired(
    target: &super::super::agent_tools::CallTarget,
    explicit: Option<&str>,
    runnable: &Value,
) -> Result<(), Value> {
    use crate::server::codex_models as codex;
    let named = explicit.or(target.preset.as_deref());
    let retired = named.filter(|choice| {
        codex::retired_choice(choice, codex::values_of(runnable, choice).as_ref())
    });
    let custom = target.options.as_ref().and_then(|options| {
        options
            .get("model")
            .filter(|model| codex::retired_model(model))
            .map(|model| format!("custom:model={model}"))
    });
    let Some(choice) = retired.map(str::to_owned).or(custom) else {
        return Ok(());
    };
    let mut refused = super::coordinator::error(codex::RETIRED_CODE, "not_submitted");
    refused["error"]["hint"] = json!(codex::retired_hint(&choice));
    Err(refused)
}

/// Before admission a refusal is keyed by the parent and observation time.
pub(super) fn emit_routed(
    parent: &SessionMeta,
    call_id: Option<&str>,
    request: &crate::managed_calls::Request,
    provider: &str,
    preset: Option<&str>,
    outcome: &str,
) {
    if !capture::enabled() {
        return;
    }
    let accepted = matches!(outcome, "explicit" | "automatic" | "continued" | "approved");
    let context = SessionContext::from_meta(parent).target_provider(provider);
    let fact = Delegation {
        purpose: Some(request.purpose),
        preset,
        risk: request
            .labels
            .get(crate::managed_calls::review::RISK)
            .map(String::as_str),
        state: accepted
            .then_some("queued")
            .or_else(|| (outcome != "astra_max_approval_pending").then_some("refused")),
        error_code: (!accepted).then_some(outcome),
        ..Delegation::default()
    };
    let key = call_id.filter(|_| accepted);
    if let Some(observation) = fact.observe(
        "routed",
        key,
        chrono::Utc::now().timestamp_millis(),
        context,
    ) {
        observation.emit();
    }
}

/// A high tier needs a reason the caller wrote; the CLI fills an omitted
/// reason with its own default, which is no reason.
fn missing_reason(request: &crate::managed_calls::Request) -> bool {
    request
        .labels
        .get("selection_reason")
        .is_none_or(|reason| reason.trim().is_empty() || reason == "Session Tools selection")
}

pub fn require_risk_reason(request: &crate::managed_calls::Request) -> Result<(), Value> {
    if request.purpose.is_review()
        && request
            .labels
            .get(crate::managed_calls::review::RISK)
            .is_some_and(|risk| risk == "high")
        && missing_reason(request)
    {
        let mut value = super::coordinator::error("risk_reason_required", "not_submitted");
        value["error"]["hint"] = json!("risk:'high' needs a concrete reason naming the risk");
        return Err(value);
    }
    Ok(())
}

/// Every reviewer preset the session's family lists admit, strongest first.
pub fn reviewers(
    presets: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
) -> Vec<Value> {
    legacy(presets, provider, preference, true)
}

/// What the caller sees of the tiers: each tier's automatic preset and the
/// cheaper presets a routine review may name, with measured costs.
pub fn routing_view(
    runnable: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    caller: (bool, Option<Option<&str>>),
    quota: Option<(&Value, i64)>,
) -> Value {
    let Some(table) = routing::TABLE.as_ref() else {
        return Value::Null;
    };
    let entry =
        |preset: &Value| json!({"preset": preset["id"], "cost": routing::cost(table, preset)});
    let high = candidates_for(runnable, provider, preference, true, caller, quota);
    let high = if high.automatic {
        high.list
    } else {
        Vec::new()
    };
    let routine = candidates_for(runnable, provider, preference, false, caller, quota);
    let routine = if routine.automatic {
        routine.list
    } else {
        Vec::new()
    };
    let (q_val, now_ms) = quota.map_or((None, 0), |(q, now)| (Some(q), now));
    let assessment = routing::high_quota_assessment(table, provider, q_val, now_ms);
    let mut out = json!({
        "evidence": table.evidence,
        "high": high.first().map(entry),
        "routine": routine.first().map(entry),
        "cheaper": routine.iter().skip(1).map(entry).collect::<Vec<_>>(),
    });
    if let Some(a) = assessment {
        out["quota_mode"] = json!(a.mode);
        out["quota_headroom"] = a.to_json();
    }
    out
}

/// Automatic preset for a fresh unnamed `analysis` (or `context_ask`) call,
/// from `models/routing.json` against the pinned generation's runnable presets.
pub fn analysis_preset(runnable: &Value, provider: &str, context_ask: bool) -> Option<String> {
    let table = routing::TABLE.as_ref()?;
    routing::analysis_choice(table, provider, runnable, context_ask)
        .and_then(|preset| preset["id"].as_str().map(str::to_owned))
}

/// Route an unnamed fresh `analysis` (or `context_ask`) call to the cheap
/// preset in `models/routing.json` when no explicit preset or Tools pin is set.
pub fn admit_analysis(
    request: &crate::managed_calls::Request,
    runnable: &Value,
    target: &mut super::super::agent_tools::CallTarget,
    preset: Option<&str>,
    config: Option<&ReviewSkillConfig>,
    caller: (bool, Option<Option<&str>>),
) {
    if !matches!(request.purpose, crate::managed_calls::Purpose::Analysis)
        || !matches!(
            request.conversation,
            crate::managed_calls::Conversation::Fresh {}
        )
        || preset.is_some()
        || target.preset.is_some()
        || target.options.is_some()
    {
        return;
    }
    let context_ask = !request.context.sessions.is_empty();
    let chosen = if let Some(config) = config {
        skills::analysis_choice(runnable, &target.agent, config, caller, context_ask)
            .and_then(|choice| choice.preset["id"].as_str().map(str::to_owned))
    } else {
        analysis_preset(runnable, &target.agent, context_ask)
    };
    if let Some(chosen) = chosen {
        tracing::info!(
            event_name = signal_codes::SignalCode::CowboyAnalysisRouted.as_str(),
            request_id = %request.request_id,
            provider = %target.agent,
            context_ask,
            preset = %chosen,
            outcome = "automatic",
            "analysis routed"
        );
        target.preset = Some(chosen);
    }
}

/// Capabilities view of `provider`'s automatic analysis / context-ask routing.
pub fn analysis_routing_view(runnable: &Value, provider: &str) -> Value {
    routing::TABLE.as_ref().map_or(Value::Null, |table| {
        routing::analysis_view(table, provider, runnable)
    })
}

/// The family/effort order that predates the routing table.
/// The reviewer families `provider` may review with, in the session's order.
/// Antigravity admits Gemini 4 Neon/Hydrogen plus Claude Opus (when Opus is
/// enabled in the session's Claude preference).
pub fn reviewer_families(
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
) -> Vec<String> {
    match provider {
        // GPT 6.2 Sol is retired for new work; a stored `sol` entry is
        // ignored rather than invalidating the owner's preferences.
        "codex" => {
            let families: Vec<_> = preference
                .gpt
                .iter()
                .filter(|family| *family != "sol")
                .cloned()
                .collect();
            if families.is_empty() {
                vec!["astra".to_owned()]
            } else {
                families
            }
        }
        "antigravity" => {
            let mut families = vec![
                "gemini-neon".to_owned(),
                "gemini-helium".to_owned(),
                "gemini-hydrogen".to_owned(),
            ];
            if preference.claude.iter().any(|family| family == "opus") {
                families.push("opus".to_owned());
            }
            families
        }
        _ => preference.claude.clone(),
    }
}

fn legacy(
    presets: &Value,
    provider: &str,
    preference: &super::super::agent_tools::ReviewPreferences,
    high_risk: bool,
) -> Vec<Value> {
    use super::super::agent_tools::ReviewEffort;
    let order = reviewer_families(provider, preference);
    let effort_policy = if provider == "codex" {
        preference.gpt_effort
    } else {
        preference.claude_effort
    };
    // High-risk reviews keep the strongest-first order whatever the policy.
    let standard = !high_risk && effort_policy == ReviewEffort::Standard;
    let mut choices: Vec<_> = presets
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|preset| {
            let model = preset["values"]["model"].as_str()?;
            if provider == "antigravity" && crate::account_controls::is_orchestrator_model(model) {
                return None;
            }
            let family = family(model)?;
            let rank = order.iter().position(|v| v == family)?;
            // Codex, Claude and Antigravity name the reasoning option apart.
            let effort = preset["values"]["reasoning_effort"]
                .as_str()
                .or(preset["values"]["effort"].as_str())
                .or(preset["values"]["thought_level"].as_str())
                .unwrap_or("default");
            let effort_rank = match (standard, effort) {
                (false, "max") | (true, "medium") => 0,
                (false, "xhigh") | (true, "default") => 1,
                (_, "high") => 2,
                (false, "default") | (true, "xhigh") => 3,
                (false, "medium") | (true, "max") => 4,
                _ => 5,
            };
            Some((rank, effort_rank, preset.clone()))
        })
        .collect();
    choices.sort_by_key(|(rank, effort, _)| (*rank, *effort));
    choices.into_iter().map(|(_, _, preset)| preset).collect()
}

/// The quota evidence of a named account, from its owner-scoped usage read
/// (`provider_accounts::usage::read_one`). A child runs on this account.
pub fn named_quota(read: &Value, now: i64, interval_ms: i64) -> Value {
    let usage = &read["usage"];
    let observed = usage["observed_at_ms"].as_i64().unwrap_or(0);
    let limits = usage.get("rate_limits").filter(|value| !value.is_null());
    let bounded =
        limits.filter(|value| serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= 8192));
    json!({
        "account": read["account_id"],
        "provider_id": read["provider_id"],
        "status": usage["status"].as_str().unwrap_or("unavailable"),
        "observed_at_ms": (observed > 0).then_some(observed),
        "stale": observed <= 0
            || now.saturating_sub(observed) > interval_ms.max(60_000) * 2
            || usage["refresh"]["stale"].as_bool().unwrap_or(true),
        "limits": bounded,
        "needs_read": limits.is_some() && bounded.is_none(),
        "reason": read.get("reason"),
        "message": read.get("message"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_demand_review_policy_stays_compact_and_names_every_gate() {
        assert!(GUIDANCE.len() <= 1024, "{} bytes", GUIDANCE.len());
        for rule in [
            "design_review",
            "1 round per task and 2 per owner turn",
            "risk:'high' needs a concrete reason",
            "3 rounds per task",
            "effective routing",
            "High only for critical",
            "verify independently",
            "Astra and Fable",
            "Pending P10",
            "same_model",
            "notify:true",
        ] {
            assert!(GUIDANCE.contains(rule), "{rule}");
        }
        assert_eq!(
            round_budgets(None),
            json!({"routine_per_task":1,"routine_per_turn":2,"high_per_task":3,"total_per_turn":6})
        );
    }

    #[test]
    fn routing_tiers_choose_and_bound_reviewers_within_the_family_lists() {
        use super::super::super::agent_tools::ReviewPreferences;
        let ids = |list: Vec<Value>| {
            list.iter()
                .map(|v| v["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let claude = json!([
            {"id":"fable-max","values":{"model":"claude-fable-5-1[1m]","effort":"max"}},
            {"id":"sonnet-high","values":{"model":"sonnet","effort":"high"}},
            {"id":"opus-default","values":{"model":"opus","effort":"default"}},
            {"id":"opus-high","values":{"model":"opus","effort":"high"}}
        ]);
        let mut preference = ReviewPreferences::default();
        let routine = candidates(&claude, "claude-code", &preference, false);
        let all = reviewers(&claude, "claude-code", &preference);
        // Opus at default effort is the automatic Claude reviewer; Fable
        // needs a high-risk call.
        assert_eq!(ids(routine.clone()), ["opus-default", "opus-high"]);
        assert_eq!(review_preset(&routine, &all, None).unwrap(), "opus-default");
        assert_eq!(
            review_preset(&routine, &all, Some("fable-max")),
            Err("preset_outside_tier")
        );
        let high = candidates(&claude, "claude-code", &preference, true);
        assert_eq!(ids(high.clone())[0], "opus-default");
        assert_eq!(
            review_preset(&high, &all, Some("fable-max")).unwrap(),
            "fable-max"
        );
        assert_eq!(
            review_preset(&high, &all, Some("sonnet-high")),
            Err("review_model_not_allowed")
        );
        // With opus-max present, routine stays on opus-default and refuses
        // opus-max.
        let claude_with_max = json!([
            {"id":"fable-max","values":{"model":"claude-fable-5-2[1m]","effort":"max"}},
            {"id":"opus-max","values":{"model":"opus","effort":"max"}},
            {"id":"opus-high","values":{"model":"opus","effort":"high"}},
            {"id":"opus-default","values":{"model":"opus","effort":"default"}}
        ]);
        let routine_with_max = candidates(&claude_with_max, "claude-code", &preference, false);
        let all_with_max = reviewers(&claude_with_max, "claude-code", &preference);
        assert_eq!(ids(routine_with_max.clone()), ["opus-default", "opus-high"]);
        assert_eq!(
            review_preset(&routine_with_max, &all_with_max, Some("opus-max")),
            Err("preset_outside_tier")
        );
        // High risk also routes automatically to opus-default; opus-high is
        // automatic only for the critical class and opus-max never is, but
        // both stay nameable explicitly.
        let high_with_max = candidates(&claude_with_max, "claude-code", &preference, true);
        assert_eq!(ids(high_with_max.clone())[0], "opus-default");
        assert_eq!(
            review_preset(&high_with_max, &all_with_max, None).unwrap(),
            "opus-default"
        );
        assert_eq!(
            review_preset(&high_with_max, &all_with_max, Some("opus-max")).unwrap(),
            "opus-max"
        );
        assert_eq!(review_preset(&[], &[], None), Err("preset_unavailable"));
        // Family lists still filter: Fable only, or Opus only.
        preference.claude = vec!["fable".into()];
        assert!(
            candidates(&claude, "claude-code", &preference, false)
                .iter()
                .all(|v| v["id"] == "fable-max")
        );
        preference.claude = vec!["opus".into()];
        assert!(
            !ids(candidates(&claude, "claude-code", &preference, true))
                .iter()
                .any(|v| v.contains("fable"))
        );
        assert_eq!(family("gpt-6.1-sol"), Some("sol"));
        assert_eq!(family("opus[1m]"), Some("opus"));
        assert_eq!(family("claude-fable-5-1[1m]"), Some("fable"));

        assert_eq!(family("gpt-6-astra"), Some("astra"));
        assert_eq!(family("gpt-6-luna"), None);
        assert_eq!(family("gpt-6.3-astra"), Some("astra"));
    }

    fn astra_6_3() -> Value {
        json!([
            {"id":"astra-6-3-medium","is_default":true,"values":{"model":"gpt-6.3-astra","reasoning_effort":"medium"}},
            {"id":"astra-6-3-low","values":{"model":"gpt-6.3-astra","reasoning_effort":"low"}},
            {"id":"astra-6-3-high","values":{"model":"gpt-6.3-astra","reasoning_effort":"high"}},
            {"id":"astra-6-3-xhigh","values":{"model":"gpt-6.3-astra","reasoning_effort":"xhigh"}},
            {"id":"astra-6-3-max","values":{"model":"gpt-6.3-astra","reasoning_effort":"max"}},
            {"id":"astra-6-3-ultra","values":{"model":"gpt-6.3-astra","reasoning_effort":"ultra"}}
        ])
    }

    fn preset_ids(list: Vec<Value>) -> Vec<String> {
        list.into_iter()
            .map(|p| p["id"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn codex_routing_uses_only_astra_6_3_tiers() {
        use super::super::super::agent_tools::{ReviewEffort, ReviewPreferences};
        let gpt = astra_6_3();
        let mut preference = ReviewPreferences::default();
        assert_eq!(preference.gpt, ["astra"]);
        let all = reviewers(&gpt, "codex", &preference);
        // Routine: medium automatically, low or medium by name, nothing stronger.
        let routine = candidates(&gpt, "codex", &preference, false);
        assert_eq!(
            preset_ids(routine.clone()),
            ["astra-6-3-medium", "astra-6-3-low"]
        );
        for stronger in ["astra-6-3-high", "astra-6-3-xhigh", "astra-6-3-max"] {
            assert_eq!(
                review_preset(&routine, &all, Some(stronger)),
                Err("preset_outside_tier"),
                "{stronger}"
            );
        }
        assert_eq!(
            review_preset(&routine, &all, Some("astra-6-3-low")).unwrap(),
            "astra-6-3-low"
        );
        // A generation with only Low still permits explicit selection.
        let low = json!([gpt[1]]);
        let choices = candidates_for(&low, "codex", &preference, false, (false, None), None);
        assert!(!choices.automatic);
        assert_eq!(preset_ids(choices.list), ["astra-6-3-low"]);
        // Declared high risk: Medium automatically; stronger efforts only by
        // name (and then the Controller's approval gate).
        let high = candidates(&gpt, "codex", &preference, true);
        assert_eq!(
            review_preset(&high, &all, None).unwrap(),
            "astra-6-3-medium"
        );
        assert_eq!(
            review_preset(&high, &all, Some("astra-6-3-max")).unwrap(),
            "astra-6-3-max"
        );
        // Economy also uses Medium.
        preference.gpt_effort = ReviewEffort::Standard;
        assert_eq!(
            preset_ids(candidates(&gpt, "codex", &preference, false))[0],
            "astra-6-3-medium"
        );
        // A stored `sol` entry is ignored, never invalid.
        preference.gpt = vec!["sol".into()];
        preference.gpt_effort = ReviewEffort::Max;
        assert!(preference.valid());
        assert_eq!(
            preset_ids(candidates(&gpt, "codex", &preference, false))[0],
            "astra-6-3-medium"
        );
        let view = routing_view(&gpt, "codex", &preference, (false, Some(None)), None);
        assert_eq!(view["routine"]["preset"], "astra-6-3-medium");
        assert_eq!(view["high"]["preset"], "astra-6-3-medium");
        assert_eq!(view["routine"]["cost"]["public"]["input_usd_per_mtok"], 8.0);
        // Analysis and context asks use Medium.
        assert_eq!(
            analysis_preset(&gpt, "codex", false).as_deref(),
            Some("astra-6-3-medium")
        );
        assert_eq!(
            analysis_preset(&gpt, "codex", true).as_deref(),
            Some("astra-6-3-medium")
        );
        // No routing row names a GPT 6.2 model.
        let table = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../models/routing.json"
        ))
        .unwrap();
        let codex = &serde_json::from_str::<Value>(&table).unwrap()["providers"]["codex"];
        assert!(!codex.to_string().contains("gpt-6.2"));
    }

    #[test]
    fn fresh_codex_calls_refuse_retired_6_2_models() {
        use super::super::super::agent_tools::CallTarget;
        let target = |preset: Option<&str>| CallTarget {
            agent: "codex".into(),
            preset: preset.map(str::to_owned),
            options: None,
        };
        // An older generation still signing 6.2 presets.
        let old = json!([
            {"id":"sol-6-2-medium","values":{"model":"gpt-6.2-sol","reasoning_effort":"medium"}},
            {"id":"renamed","values":{"model":"gpt-6.2-astra","reasoning_effort":"medium"}}
        ]);
        for explicit in [
            "sol-6-2-medium",
            "sol-6-2-max",
            "astra-max",
            "astra-medium",
            "renamed",
        ] {
            let refused = refuse_retired(&target(None), Some(explicit), &old).unwrap_err();
            assert_eq!(refused["error"]["code"], "model_retired", "{explicit}");
            assert!(
                refused["error"]["hint"]
                    .as_str()
                    .unwrap()
                    .contains("astra-6-3-medium")
            );
        }
        // A Tools pin or custom option map naming 6.2 is refused too.
        assert!(refuse_retired(&target(Some("sol-6-2-high")), None, &old).is_err());
        let mut custom = target(None);
        custom.options = Some([("model".to_owned(), "gpt-6.2-sol".to_owned())].into());
        assert!(refuse_retired(&custom, None, &old).is_err());
        // 6.3 choices pass, and automatic routing never sees 6.2.
        assert!(refuse_retired(&target(None), Some("astra-6-3-medium"), &astra_6_3()).is_ok());
        assert!(refuse_retired(&target(None), None, &old).is_ok());
        assert_eq!(
            crate::server::codex_models::without_retired(&old),
            json!([])
        );
    }

    #[test]
    fn a_6_2_review_child_continues_without_substitution() {
        let preference = super::super::super::agent_tools::ReviewPreferences::default();
        // The child's pinned 6.2 generation: continuation admission resolves
        // its recorded preset there and never chooses another one.
        let pinned = json!([
            {"id":"astra-max","values":{"model":"gpt-6.2-astra","reasoning_effort":"max"}},
            {"id":"astra-medium","values":{"model":"gpt-6.2-astra","reasoning_effort":"medium"}},
            {"id":"sol-6-2-max","values":{"model":"gpt-6.2-sol","reasoning_effort":"max"}}
        ]);
        let mut round: crate::managed_calls::Request = serde_json::from_value(json!({
            "schema":1,"request_id":"r","purpose":"review","instruction":"Confirm the fixes",
            "context":{"scope":"current-worktree"},"access":"read-only",
            "conversation":{"mode":"continue","child_session_id":"sess-child"}
        }))
        .unwrap();
        let fresh_turn = ReviewRoundCounts {
            child_total: 1,
            ..Default::default()
        };
        let admit = |request: &crate::managed_calls::Request, preset: &str| {
            admit_continuation(
                request,
                &pinned,
                "codex",
                &preference,
                (Some(preset), false, fresh_turn),
                false,
            )
        };
        assert!(admit(&round, "sol-6-2-max").is_ok());
        assert!(admit(&round, "astra-medium").is_ok());
        assert!(admit(&round, "astra-max").is_ok());
        round.labels.insert("review_risk".into(), "high".into());
        round.labels.insert(
            "selection_reason".into(),
            "the fix rewrote a durable writer".into(),
        );
        assert!(admit(&round, "astra-max").is_ok());
        assert!(admit(&round, "sol-6-2-max").is_ok());
    }

    #[test]
    fn caller_model_exclusion_covers_every_package_running_it() {
        let options =
            json!([{"id":"model","currentValue":"opus[1m]"},{"id":"effort","currentValue":"high"}]);
        assert_eq!(caller_family(Some(&options)), Some(Some("opus")));
        assert_eq!(
            caller_family(Some(&json!([{"id":"model","currentValue":"sonnet"}]))),
            Some(None)
        );
        assert_eq!(caller_family(None), None);
        let claude = json!([
            {"id":"fable-max","values":{"model":"claude-fable-5-1[1m]","effort":"max"}},
            {"id":"opus-high","values":{"model":"opus","effort":"high"}}
        ]);
        let ids = |v: Value| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|p| p["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(exclude_caller_model(&claude, true, Some(Some("opus")))),
            ["fable-max"]
        );
        // Another vendor's package can run the same model: still excluded.
        assert_eq!(
            ids(exclude_caller_model(&claude, false, Some(Some("opus")))),
            ["fable-max"]
        );
        // A known non-reviewer caller (Sonnet) keeps every reviewer.
        assert_eq!(
            ids(exclude_caller_model(&claude, true, Some(None))),
            ["fable-max", "opus-high"]
        );
        // An unknown caller model offers no same-vendor reviewer.
        assert!(ids(exclude_caller_model(&claude, true, None)).is_empty());
        assert_eq!(ids(exclude_caller_model(&claude, false, None)).len(), 2);
        let preference = super::super::super::agent_tools::ReviewPreferences::default();
        // An Opus caller's routine Claude review has no Opus reviewer left.
        let request: crate::managed_calls::Request = serde_json::from_value(json!({
            "schema":1,"request_id":"r","purpose":"review","instruction":"i",
            "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}
        })).unwrap();
        let none = exclude_caller_model(&json!([claude[1].clone()]), true, Some(Some("opus")));
        let refused = admit(
            &request,
            &none,
            "claude-code",
            &preference,
            None,
            (true, Some(Some("opus"))),
            None,
        )
        .unwrap_err();
        assert_eq!(refused["error"]["code"], "preset_unavailable");
        let fable_only = exclude_caller_model(&claude, true, Some(Some("opus")));
        // An explicit Fable request can cross the routine tier.
        assert_eq!(
            admit(
                &request,
                &fable_only,
                "claude-code",
                &preference,
                Some("fable-max"),
                (true, Some(Some("opus"))),
                None
            )
            .unwrap(),
            "fable-max"
        );
        // Unnamed high-risk reviews still avoid Fable.
        let mut high = request.clone();
        high.labels.insert("review_risk".into(), "high".into());
        high.labels
            .insert("selection_reason".into(), "persistence".into());
        let caller = (true, Some(Some("opus")));
        assert_eq!(
            admit(
                &high,
                &claude,
                "claude-code",
                &preference,
                None,
                caller,
                None
            )
            .unwrap_err()["error"]["code"],
            "preset_unavailable"
        );
        assert_eq!(
            admit(
                &high,
                &claude,
                "claude-code",
                &preference,
                Some("fable-max"),
                caller,
                None
            )
            .unwrap(),
            "fable-max"
        );
        // A Sol caller's routine GPT review falls to the cheaper Astra preset.
        let gpt = json!([
            {"id":"astra-max","values":{"model":"gpt-6.2-astra","reasoning_effort":"max"}},
            {"id":"astra-medium","values":{"model":"gpt-6.2-astra","reasoning_effort":"medium"}},
            {"id":"sol-6-2-max","values":{"model":"gpt-6.2-sol","reasoning_effort":"max"}}
        ]);
        let without_sol = exclude_caller_model(&gpt, true, Some(Some("sol")));
        assert_eq!(
            admit(
                &request,
                &without_sol,
                "codex",
                &preference,
                None,
                (true, Some(Some("sol"))),
                None
            )
            .unwrap(),
            "astra-medium"
        );
    }

    #[test]
    fn a_continued_review_round_stays_inside_its_declared_tier() {
        let request = serde_json::from_value(json!({
            "schema":1,"request_id":"r","purpose":"review","instruction":"Check fixes",
            "context":{"scope":"current-worktree"},"access":"read-only",
            "conversation":{"mode":"continue","child_session_id":"sess-child"}
        }))
        .unwrap();
        let presets = json!([{"id":"opus-max","values":{"model":"opus","effort":"max"}}]);
        let config = ReviewSkillConfig::default();
        let result = admit_continuation_with_config(
            &request,
            &presets,
            "claude-deepseek",
            &Default::default(),
            (Some("opus-max"), false, Default::default()),
            false,
            ReviewAdmission {
                config: Some(&config),
                ..Default::default()
            },
        );
        assert_eq!(result.unwrap_err()["error"]["code"], "preset_outside_tier");
    }

    #[test]
    fn relaxed_calls_keep_explicit_presets_through_exhausted_rounds() {
        let preference = super::super::super::agent_tools::ReviewPreferences::default();
        let exhausted = ReviewRoundCounts {
            child_total: 9,
            child_in_turn: 9,
            total_in_turn: 9,
            routine_in_turn: 9,
            task_in_turn: 9,
            ..Default::default()
        };
        for purpose in ["review", "design_review"] {
            let mut request: crate::managed_calls::Request = serde_json::from_value(json!({
                "schema":1,"request_id":"r","purpose":purpose,"instruction":"Check the fixes",
                "context":{"scope":"current-worktree"},"access":"read-only",
                "conversation":{"mode":"fresh"},"labels":{"review_task":"t1"}
            }))
            .unwrap();
            for (provider, id, model, family) in [
                ("codex", "astra-6-3-max", "gpt-6.3-astra", "astra"),
                ("claude-code", "fable-max", "claude-fable-5-1", "fable"),
                (
                    "antigravity",
                    "gemini-neon-xhigh",
                    "gemini-4-neon",
                    "gemini-neon",
                ),
            ] {
                let presets = json!([{"id":id,"values":{"model":model,"effort":"max"}}]);
                let caller = (true, Some(Some(family)));
                assert_eq!(
                    admit(
                        &request,
                        &presets,
                        provider,
                        &preference,
                        Some(id),
                        caller,
                        None
                    )
                    .unwrap(),
                    id
                );
                assert!(
                    admit(
                        &request,
                        &presets,
                        provider,
                        &preference,
                        Some("unsigned"),
                        caller,
                        None
                    )
                    .is_err()
                );
                assert!(check_fresh_rounds(&request, provider, true, Some(id), exhausted).is_ok());
                let mut continued = request.clone();
                continued.conversation = serde_json::from_value(
                    json!({"mode":"continue","child_session_id":"sess-child"}),
                )
                .unwrap();
                assert!(
                    admit_continuation(
                        &continued,
                        &presets,
                        provider,
                        &preference,
                        (Some(id), true, exhausted),
                        true
                    )
                    .is_ok()
                );
            }
            assert_eq!(
                check_fresh_rounds(&request, "codex-deepseek", false, None, exhausted).unwrap_err()
                    ["error"]["code"],
                "review_rounds_exhausted"
            );
            assert_eq!(
                admit_continuation(
                    &request,
                    &json!([]),
                    "claude-deepseek",
                    &preference,
                    (None, true, exhausted),
                    false
                )
                .unwrap_err()["error"]["code"],
                "review_rounds_exhausted"
            );
            request.labels.insert("review_risk".into(), "high".into());
            assert_eq!(
                admit_continuation(
                    &request,
                    &astra_6_3(),
                    "codex",
                    &preference,
                    (Some("astra-6-3-max"), true, exhausted),
                    false
                )
                .unwrap_err()["error"]["code"],
                "risk_reason_required"
            );
        }
    }

    #[test]
    fn antigravity_reviews_admit_gemini_neon_hydrogen_and_opus_for_any_caller_model() {
        let presets = json!([
            {"id":"orchestrator-neon","values":{"model":"gemini-pro-orchestrator-neon"}},
            {"id":"gemini-neon-high","values":{"model":"gemini-4-neon","thought_level":"high"}},
            {"id":"gemini-neon-xhigh","values":{"model":"gemini-4-neon","thought_level":"xhigh"}},
            {"id":"gemini-helium-xhigh","values":{"model":"gemini-helium","thought_level":"xhigh"}},
            {"id":"gemini-helium-high","values":{"model":"gemini-helium","thought_level":"high"}},
            {"id":"claude-opus-high","values":{"model":"claude-opus-5-5","thought_level":"high"}},
            {"id":"claude-sonnet-high","values":{"model":"claude-sonnet-5-5","thought_level":"high"}},
            {"id":"claude-fable-high","values":{"model":"claude-fable-5-2","thought_level":"high"}},
        ]);
        let preference = super::super::super::agent_tools::ReviewPreferences {
            claude: vec!["fable".into(), "opus".into()],
            ..Default::default()
        };
        assert_eq!(
            reviewer_families("antigravity", &preference),
            ["gemini-neon", "gemini-helium", "gemini-hydrogen", "opus"]
        );
        let high = candidates(&presets, "antigravity", &preference, true);
        let high_ids: Vec<_> = high.iter().filter_map(|c| c["id"].as_str()).collect();
        assert_eq!(
            high_ids,
            [
                "gemini-neon-high",
                "gemini-neon-xhigh",
                "gemini-helium-xhigh",
                "gemini-helium-high",
                "claude-opus-high",
            ]
        );
        let routine = candidates(&presets, "antigravity", &preference, false);
        let routine_ids: Vec<_> = routine.iter().filter_map(|c| c["id"].as_str()).collect();
        assert_eq!(
            routine_ids,
            [
                "gemini-neon-high",
                "gemini-helium-xhigh",
                "gemini-helium-high",
                "claude-opus-high",
            ]
        );
        assert_eq!(
            review_preset(&routine, &high, Some("gemini-neon-xhigh")),
            Err("preset_outside_tier")
        );
        assert_eq!(
            review_preset(&routine, &high, Some("claude-sonnet-high")),
            Err("review_model_not_allowed")
        );
        assert_eq!(
            review_preset(&routine, &high, Some("orchestrator-neon")),
            Err("review_model_not_allowed")
        );
        let orch_caller = json!([{"id":"model","currentValue":"gemini-pro-orchestrator-neon"}]);
        assert_eq!(caller_family(Some(&orch_caller)), Some(Some("gemini-neon")));
        assert!(!managed_call_model_allowed(
            "antigravity",
            Some("gemini-pro-orchestrator-neon")
        ));
        assert!(managed_call_model_allowed(
            "antigravity",
            Some("gemini-4-neon")
        ));
        let routine_req: crate::managed_calls::Request = serde_json::from_value(json!({
            "schema":1,"request_id":"r-ag","purpose":"review","instruction":"i",
            "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"},
            "labels":{"review_risk":"routine"}
        })).unwrap();
        assert_eq!(
            admit(
                &routine_req,
                &presets,
                "antigravity",
                &preference,
                None,
                (false, Some(Some("opus"))),
                None
            )
            .unwrap(),
            "gemini-neon-high"
        );
        assert_eq!(
            admit(
                &routine_req,
                &presets,
                "antigravity",
                &preference,
                Some("claude-opus-high"),
                (false, Some(Some("opus"))),
                None
            )
            .unwrap(),
            "claude-opus-high"
        );
        // The caller's own model keeps its tier's usual reviewer.
        assert_eq!(
            admit(
                &routine_req,
                &presets,
                "antigravity",
                &preference,
                None,
                (true, Some(Some("gemini-neon"))),
                None
            )
            .unwrap(),
            "gemini-neon-high"
        );
        assert_eq!(
            admit(
                &routine_req,
                &presets,
                "antigravity",
                &preference,
                Some("gemini-neon-high"),
                (true, Some(Some("gemini-neon"))),
                None
            )
            .unwrap(),
            "gemini-neon-high"
        );
    }

    #[test]
    fn analysis_routing_picks_cheap_presets_without_widening_reviewers() {
        let codex = astra_6_3();
        assert_eq!(
            analysis_preset(&codex, "codex", false).as_deref(),
            Some("astra-6-3-medium")
        );
        assert_eq!(
            analysis_preset(&codex, "codex", true).as_deref(),
            Some("astra-6-3-medium")
        );
        // A generation without GPT-6.3-Astra gets no routed analysis preset:
        // nothing falls back to GPT 6.2 or Luna.
        let retired = json!([
            {"id":"astra-max","values":{"model":"gpt-6.2-astra","reasoning_effort":"max"}},
            {"id":"sol-6-2-medium","values":{"model":"gpt-6.2-sol","reasoning_effort":"medium"}},
            {"id":"luna-6-max","values":{"model":"gpt-6-luna","reasoning_effort":"max"}}
        ]);
        assert_eq!(analysis_preset(&retired, "codex", true), None);
        let claude = json!([
            {"id":"sonnet-xhigh","values":{"model":"sonnet","effort":"xhigh"}},
            {"id":"opus-high","values":{"model":"opus","effort":"high"}},
            {"id":"sonnet-medium","values":{"model":"sonnet","effort":"medium"}}
        ]);
        assert_eq!(
            analysis_preset(&claude, "claude-code", false).as_deref(),
            Some("sonnet-medium")
        );
        let agy = json!([
            {"id":"orchestrator-neon","values":{"model":"gemini-pro-orchestrator-neon"}},
            {"id":"gemini-neon-high","values":{"model":"gemini-4-neon","thought_level":"high"}},
            {"id":"gemini-helium-xhigh","values":{"model":"gemini-helium","thought_level":"xhigh"}},
            {"id":"gemini-helium-high","values":{"model":"gemini-helium","thought_level":"high"}},
            {"id":"claude-opus-high","values":{"model":"claude-opus-5-5","thought_level":"high"}}
        ]);
        assert_eq!(
            analysis_preset(&agy, "antigravity", false).as_deref(),
            Some("gemini-helium-high")
        );
        assert_eq!(
            analysis_preset(&agy, "antigravity", true).as_deref(),
            Some("gemini-helium-high")
        );
        let view = analysis_routing_view(&agy, "antigravity");
        assert_eq!(view["automatic"]["preset"], "gemini-helium-high");
        assert_eq!(view["context_ask"]["preset"], "gemini-helium-high");
        let orch_only =
            json!([{"id":"orchestrator-neon","values":{"model":"gemini-pro-orchestrator-neon"}}]);
        assert_eq!(analysis_preset(&orch_only, "antigravity", false), None);
        assert_eq!(analysis_preset(&orch_only, "antigravity", true), None);
        // Non-reviewer analysis families remain excluded from reviewer families.
        assert_eq!(family("gemini-4-neon"), Some("gemini-neon"));
        assert_eq!(family("gemini-helium"), Some("gemini-helium"));
        assert_eq!(family("gemini-4-hydrogen"), Some("gemini-hydrogen"));
        assert_eq!(family("gpt-6-luna"), None);
        assert_eq!(family("sonnet"), None);
    }

    #[test]
    fn named_quota_reports_the_account_read_and_its_freshness() {
        let fresh = json!({"account_id":"a","provider_id":"claude-code","usage":{
            "status":"available","observed_at_ms":1000,
            "rate_limits":{"rateLimitsByLimitId":{"claude-seven_day":{"primary":{"usedPercent":62}}}},
            "refresh":{"stale":false}}});
        let view = named_quota(&fresh, 2000, 60_000);
        assert_eq!(view["account"], "a");
        assert_eq!(view["status"], "available");
        assert_eq!(view["stale"], false);
        assert_eq!(
            view["limits"]["rateLimitsByLimitId"]["claude-seven_day"]["primary"]["usedPercent"],
            62
        );
        // Old, refresh-stale or refused reads are never ample evidence.
        assert_eq!(named_quota(&fresh, 1000 + 200_000, 60_000)["stale"], true);
        let refused =
            json!({"account_id":"a","reason":"native_login_required","message":"Sign in"});
        let view = named_quota(&refused, 2000, 60_000);
        assert_eq!(view["status"], "unavailable");
        assert_eq!(view["stale"], true);
        assert_eq!(view["reason"], "native_login_required");
        assert!(view["limits"].is_null());
    }

    #[test]
    fn codex_high_risk_routes_to_astra_6_3_medium_even_with_ample_quota() {
        use super::super::super::agent_tools::ReviewPreferences;
        let gpt = astra_6_3();
        let preference = ReviewPreferences::default();
        let now_ms: i64 = 1_795_515_292_000;
        let now_s = now_ms / 1000;
        let mk_quota = |used: f64, hours_left: f64, stale: bool| {
            json!({
                "status": "available",
                "stale": stale,
                "limits": {
                    "rateLimitsByLimitId": {
                        "codex": {
                            "primary": {
                                "usedPercent": used,
                                "windowDurationMins": 10080,
                                "resetsAt": now_s + (hours_left * 3600.0) as i64
                            }
                        }
                    }
                }
            })
        };

        // 1. Even with ample fresh quota (10% used, 90% left), Codex high risk
        // routes to Astra 6.3 Medium, never a stronger effort.
        let ample = mk_quota(10.0, 165.0, false);
        let view = routing_view(
            &gpt,
            "codex",
            &preference,
            (false, Some(None)),
            Some((&ample, now_ms)),
        );
        assert_eq!(view["high"]["preset"], "astra-6-3-medium");
        assert_eq!(view["routine"]["preset"], "astra-6-3-medium");
        assert!(view.get("quota_mode").is_none());

        // Codex has only Astra, so the same-model preference falls back.
        let high_req: crate::managed_calls::Request = serde_json::from_value(json!({
            "schema":1,"request_id":"r-high","purpose":"review","instruction":"i",
            "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"},
            "labels":{"review_risk":"high","selection_reason":"critical state machine"}
        })).unwrap();
        let astra_same = admit(
            &high_req,
            &gpt,
            "codex",
            &preference,
            None,
            (true, Some(Some("astra"))),
            Some((&ample, now_ms)),
        )
        .unwrap();
        assert_eq!(astra_same, "astra-6-3-medium");
        assert_eq!(
            admit(
                &high_req,
                &gpt,
                "codex",
                &preference,
                None,
                (true, Some(Some("sol"))),
                Some((&ample, now_ms))
            )
            .unwrap(),
            "astra-6-3-medium"
        );
        // Explicit effort is independent of the automatic tier.
        assert_eq!(
            admit(
                &high_req,
                &gpt,
                "codex",
                &preference,
                Some("astra-6-3-max"),
                (false, Some(None)),
                Some((&ample, now_ms))
            )
            .unwrap(),
            "astra-6-3-max"
        );
        // Routine reviews accept stronger signed choices too.
        let routine_req: crate::managed_calls::Request = serde_json::from_value(json!({
            "schema":1,"request_id":"r-routine","purpose":"review","instruction":"i",
            "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"},
            "labels":{"review_risk":"routine"}
        })).unwrap();
        for stronger in ["astra-6-3-high", "astra-6-3-max"] {
            let chosen = admit(
                &routine_req,
                &gpt,
                "codex",
                &preference,
                Some(stronger),
                (false, Some(None)),
                Some((&ample, now_ms)),
            )
            .unwrap();
            assert_eq!(chosen, stronger);
        }
    }
}
