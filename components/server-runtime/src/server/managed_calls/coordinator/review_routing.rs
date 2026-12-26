//! Cached quota lookup, capabilities review fields, and review admission routing.

use cowboy_provider_sdk as provider_sdk;
use serde_json::{Value, json};

use super::super::super::{AppState, agent_tools, background_tasks::CallOrigin, provider_accounts};
use super::super::selection::{self, ReviewAdmission};
use super::error;
use crate::managed_calls::Purpose;
use crate::managed_calls::service::Ledger;
use crate::managed_calls::{Conversation, Request};
use crate::provider_account::ProviderAccountId;
use crate::store::preferences::skills::{PROVIDERS, ReviewSkillConfig};

/// Caller context carried into route/preset admission gates.
pub(super) struct CallAdmissionCtx<'a> {
    pub origin: &'a CallOrigin,
    pub requested: &'a str,
    pub ask: bool,
    pub call_id: String,
}

impl<'a> CallAdmissionCtx<'a> {
    pub(super) fn new(
        origin: &'a CallOrigin,
        requested: &'a str,
        ask: bool,
        request: &Request,
    ) -> Self {
        Self {
            origin,
            requested,
            ask,
            call_id: super::super::release::mint_call_id(request),
        }
    }
}

/// Cached quota evidence for review selection: each named default account's
/// own usage read. The retired legacy cards have no Service collector, so a
/// child on a `default` account has no quota evidence.
pub(super) async fn quota_evidence(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    named: &[ProviderAccountId],
) -> Value {
    if !state.product_auth_enabled || meta.owner_user_id.is_some() {
        let now = chrono::Utc::now().timestamp_millis();
        let interval = state
            .usage
            .cached_view(|snapshot, _, _| snapshot.refresh_interval_ms)
            .await;
        let mut accounts = Vec::new();
        if let Some(owner) = meta.owner_user_id.as_deref() {
            for id in named {
                let read = provider_accounts::usage::read_one(&state.accounts, owner, id)
                    .await
                    .unwrap_or_else(|code| json!({"account_id":id,"reason":code}));
                accounts.push(selection::named_quota(&read, now, interval));
            }
        }
        json!({"observed_now_ms":now,"accounts":accounts,"unavailable_accounts":[]})
    } else {
        json!({"status":"permission_denied"})
    }
}

pub(super) async fn account_quota(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    account: &ProviderAccountId,
) -> Option<(Value, i64)> {
    if account.is_default() || (state.product_auth_enabled && meta.owner_user_id.is_none()) {
        return None;
    }
    let owner = meta.owner_user_id.as_deref()?;
    let now = chrono::Utc::now().timestamp_millis();
    let interval = state
        .usage
        .cached_view(|snapshot, _, _| snapshot.refresh_interval_ms)
        .await;
    let read = provider_accounts::usage::read_one(&state.accounts, owner, account)
        .await
        .ok()?;
    Some((selection::named_quota(&read, now, interval), now))
}

/// Whether `agent` is the caller's own vendor, and the reviewer family of the
/// model the caller currently runs.
fn caller_model(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    agent: &str,
) -> (bool, Option<Option<&'static str>>) {
    (
        agent_tools::same_family(agent, &meta.provider),
        selection::caller_family(state.supervisor.observed_configuration(&meta.id).as_ref()),
    )
}

fn analysis_caller(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    provider: &str,
) -> (bool, Option<Option<&'static str>>) {
    (
        agent_tools::same_family(provider, &meta.provider),
        selection::skills::analysis_caller_family(
            state.supervisor.observed_configuration(&meta.id).as_ref(),
        ),
    )
}

pub(super) async fn config_for_request(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    request: &Request,
    explicit: Option<&str>,
    targets: &[agent_tools::CallTarget],
) -> Result<Option<ReviewSkillConfig>, Value> {
    if request.purpose.is_review()
        || (request.purpose == Purpose::Analysis
            && matches!(request.conversation, Conversation::Fresh {})
            && explicit.is_none()
            && targets.iter().any(|target| {
                PROVIDERS.contains(&target.agent.as_str())
                    && target.preset.is_none()
                    && target.options.is_none()
            }))
    {
        return super::super::super::cowboy_skills::read_session(state, meta)
            .await
            .map(|prefs| prefs.review)
            .map_err(|code| error(code, "not_submitted"));
    }
    Ok(None)
}

/// A Provider's review view for capabilities: routine order, routing and
/// whether any reviewer is eligible for this caller.
#[allow(clippy::too_many_arguments)] // Shared capability/admission inputs.
pub(super) fn review_fields(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    provider: &str,
    runnable: &Value,
    policy: &agent_tools::CallsPolicy,
    available: bool,
    quota: Option<(&Value, i64)>,
    config: Option<&ReviewSkillConfig>,
) -> Value {
    let caller = caller_model(state, meta, provider);
    let config = config.filter(|_| PROVIDERS.contains(&provider));
    let order = |high| {
        config.map_or_else(
            || selection::candidates_for(runnable, provider, &policy.review, high, caller, quota),
            |config| {
                selection::skills::review_order(
                    runnable,
                    provider,
                    &policy.review,
                    config,
                    selection::skills::Tier {
                        purpose: Purpose::Review,
                        high,
                    },
                    caller,
                    quota,
                )
                .0
            },
        )
    };
    let routine = order(false);
    let high = order(true);
    let review_routing = config.map_or_else(
        || selection::routing_view(runnable, provider, &policy.review, caller, quota),
        |config| {
            selection::skills::review_view(
                runnable,
                provider,
                &policy.review,
                config,
                caller,
                quota,
            )
        },
    );
    let analysis_routing = if let Some(config) = config {
        if policy.targets.iter().any(|target| {
            target.agent == provider && (target.preset.is_some() || target.options.is_some())
        }) {
            json!({"source":"tools","automatic":null,"context_ask":null})
        } else {
            selection::skills::analysis_view(
                runnable,
                provider,
                config,
                analysis_caller(state, meta, provider),
            )
        }
    } else {
        selection::analysis_routing_view(runnable, provider)
    };
    json!({
        "review_candidates": routine.list.iter().filter_map(|p| p["id"].as_str()).collect::<Vec<_>>(),
        "review_routing": review_routing,
        "analysis_routing": analysis_routing,
        "same_vendor": caller.0,
        // Analysis may run where no reviewer is eligible; a high-risk review
        // may still name an explicit-only reviewer.
        "review_available": available && !(routine.list.is_empty() && high.list.is_empty()),
    })
}

#[allow(clippy::too_many_arguments)] // The admission inputs of one managed call.
pub(super) async fn route_call(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    request: &Request,
    runnable: &Value,
    target: &mut agent_tools::CallTarget,
    (preference, owner_turn): (&agent_tools::ReviewPreferences, i64),
    preset: Option<&str>,
    ctx: &CallAdmissionCtx<'_>,
    config: Option<&ReviewSkillConfig>,
    quota: Option<(&Value, i64)>,
) -> Result<(), Value> {
    if request.purpose.is_review() {
        return route_review(
            state,
            meta,
            ledger,
            request,
            runnable,
            target,
            (preference, owner_turn),
            preset,
            ctx,
            config,
            quota,
        )
        .await;
    }
    if !selection::relaxed_first_party_provider(&target.agent)
        && let Some(explicit) = preset
    {
        super::fable_gate::admit_analysis_fable(
            state,
            meta,
            preference,
            owner_turn,
            request,
            runnable,
            &target.agent,
            explicit,
        )
        .await?;
        super::astra_gate::admit_analysis_astra_max(
            state,
            meta,
            owner_turn,
            request,
            runnable,
            &target.agent,
            explicit,
            ctx,
        )
        .await?;
    }
    let caller = analysis_caller(state, meta, &target.agent);
    selection::admit_analysis(
        request,
        runnable,
        target,
        preset,
        config.filter(|_| PROVIDERS.contains(&target.agent.as_str())),
        caller,
    );
    Ok(())
}

async fn continuation_record(
    ledger: &Ledger,
    child: &str,
) -> Result<crate::managed_calls::lifecycle::Record, Value> {
    match ledger.child(child).await {
        Ok(Some(previous)) => Ok(previous),
        Ok(None) => Err(error("conversation_unavailable", "not_submitted")),
        Err(_) => Err(error("capacity", "not_submitted")),
    }
}

#[allow(clippy::too_many_arguments)] // The admission inputs of one continued review.
async fn route_review_continuation(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    request: &Request,
    runnable: &Value,
    target: &agent_tools::CallTarget,
    preference: &agent_tools::ReviewPreferences,
    owner_turn: i64,
    same_vendor: bool,
    child_session_id: &str,
    ctx: &CallAdmissionCtx<'_>,
    config: Option<&ReviewSkillConfig>,
) -> Result<(), Value> {
    let previous = continuation_record(ledger, child_session_id).await?;
    let origin_task = match ledger.child_origin(child_session_id).await {
        Ok(origin) => origin.and_then(|first| {
            first
                .labels
                .get(crate::managed_calls::review::TASK)
                .cloned()
        }),
        Err(_) => return Err(error("capacity", "not_submitted")),
    };
    let req_task = request
        .labels
        .get(crate::managed_calls::review::TASK)
        .map(String::as_str);
    if let (Some(req_t), Some(orig_t)) = (req_task, origin_task.as_deref())
        && req_t != orig_t
    {
        return Err(error("invalid_contract", "not_submitted"));
    }
    let task = req_task.or(origin_task.as_deref());
    let Ok(counts) = ledger
        .review_round_counts(owner_turn, request.purpose, task, Some(child_session_id))
        .await
    else {
        return Err(error("capacity", "not_submitted"));
    };
    let ui_approval_path = ctx.ask || matches!(ctx.origin, CallOrigin::Gateway);
    let gated = !selection::relaxed_first_party_provider(&target.agent);
    if gated && let Some(child_preset) = previous.preset.as_deref() {
        super::fable_gate::admit_review_fable(
            state,
            meta,
            preference,
            owner_turn,
            request,
            runnable,
            &target.agent,
            same_vendor,
            child_preset,
            true,
        )
        .await?;
        if !ui_approval_path {
            super::astra_gate::admit_review_astra_max(
                state,
                meta,
                owner_turn,
                request,
                runnable,
                &target.agent,
                same_vendor,
                child_preset,
                true,
                ctx,
            )
            .await?;
        }
    }
    selection::admit_continuation_with_config(
        request,
        runnable,
        &target.agent,
        preference,
        (previous.preset.as_deref(), task.is_some(), counts),
        same_vendor,
        ReviewAdmission {
            config,
            parent: Some(meta),
            call_id: Some(&ctx.call_id),
        },
    )?;
    if gated
        && ui_approval_path
        && let Some(child_preset) = previous.preset.as_deref()
    {
        super::astra_gate::admit_review_astra_max(
            state,
            meta,
            owner_turn,
            request,
            runnable,
            &target.agent,
            same_vendor,
            child_preset,
            true,
            ctx,
        )
        .await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)] // The admission inputs of one review.
async fn route_review(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    request: &Request,
    runnable: &Value,
    target: &mut agent_tools::CallTarget,
    (preference, owner_turn): (&agent_tools::ReviewPreferences, i64),
    preset: Option<&str>,
    ctx: &CallAdmissionCtx<'_>,
    config: Option<&ReviewSkillConfig>,
    quota: Option<(&Value, i64)>,
) -> Result<(), Value> {
    let caller = caller_model(state, meta, &target.agent);
    if let Conversation::Continue { child_session_id } = &request.conversation {
        return route_review_continuation(
            state,
            meta,
            ledger,
            request,
            runnable,
            target,
            preference,
            owner_turn,
            caller.0,
            child_session_id,
            ctx,
            config,
        )
        .await;
    }
    let task = request
        .labels
        .get(crate::managed_calls::review::TASK)
        .map(String::as_str);
    let Ok(counts) = ledger
        .review_round_counts(owner_turn, request.purpose, task, None)
        .await
    else {
        return Err(error("capacity", "not_submitted"));
    };
    selection::check_fresh_rounds_with_config(
        request,
        &target.agent,
        caller.0,
        preset,
        counts,
        ReviewAdmission {
            config,
            parent: Some(meta),
            call_id: Some(&ctx.call_id),
        },
    )?;
    let ui_approval_path = ctx.ask || matches!(ctx.origin, CallOrigin::Gateway);
    if !selection::relaxed_first_party_provider(&target.agent)
        && let Some(explicit) = preset
    {
        super::fable_gate::admit_review_fable(
            state,
            meta,
            preference,
            owner_turn,
            request,
            runnable,
            &target.agent,
            caller.0,
            explicit,
            false,
        )
        .await?;
        if !ui_approval_path {
            super::astra_gate::admit_review_astra_max(
                state,
                meta,
                owner_turn,
                request,
                runnable,
                &target.agent,
                caller.0,
                explicit,
                false,
                ctx,
            )
            .await?;
        }
    }
    let chosen = selection::admit_with_config(
        request,
        runnable,
        &target.agent,
        preference,
        preset,
        caller,
        quota,
        ReviewAdmission {
            config,
            parent: Some(meta),
            call_id: Some(&ctx.call_id),
        },
    )?;
    let gated = !selection::relaxed_first_party_provider(&target.agent);
    if gated && preset.is_none() {
        super::fable_gate::admit_review_fable(
            state,
            meta,
            preference,
            owner_turn,
            request,
            runnable,
            &target.agent,
            caller.0,
            &chosen,
            false,
        )
        .await?;
    }
    if gated && (preset.is_none() || ui_approval_path) {
        super::astra_gate::admit_review_astra_max(
            state,
            meta,
            owner_turn,
            request,
            runnable,
            &target.agent,
            caller.0,
            &chosen,
            false,
            ctx,
        )
        .await?;
    }
    target.preset = Some(chosen);
    target.options = None;
    Ok(())
}

/// Soft response budget for `calls.capabilities()` so it stays safely below
/// the 16 KiB `cowboy_read` limit even as providers and presets grow.
const CAPABILITIES_SOFT_BUDGET_BYTES: usize = 15_000;

/// Compact one projected quota entry for `calls.capabilities()` only.
/// Admission reads `account_quota()` directly and never passes through this
/// projection, so quota-pace routing keeps full fidelity.
fn compact_quota_account(account: &mut Value) {
    let Some(limits) = account.get_mut("limits").and_then(Value::as_object_mut) else {
        return;
    };
    if let Some(by_id) = limits.get("rateLimitsByLimitId").and_then(Value::as_object)
        && !by_id.is_empty()
        && let Some(top) = limits.get("rateLimits")
        && by_id.values().any(|entry| {
            entry.get("primary") == top.get("primary")
                && entry.get("secondary") == top.get("secondary")
        })
    {
        limits.remove("rateLimits");
    }
    if let Some(credits) = limits
        .get_mut("rateLimitResetCredits")
        .and_then(Value::as_object_mut)
        && let Some(items) = credits.get_mut("credits").and_then(Value::as_array_mut)
    {
        for item in items {
            if let Some(obj) = item.as_object_mut() {
                obj.remove("description");
            }
        }
    }
}

/// Keep the `calls.capabilities()` JSON response safely under the 16 KiB
/// CodeAct limit without altering provider/preset/routing fields consumed by
/// callers or workspace routing scripts.
pub(super) fn compact_capabilities_payload(mut payload: Value) -> Value {
    if let Some(accounts) = payload
        .pointer_mut("/quota/accounts")
        .and_then(Value::as_array_mut)
    {
        for account in accounts {
            compact_quota_account(account);
        }
    }
    let bytes = serde_json::to_vec(&payload).map_or(usize::MAX, |b| b.len());
    if bytes > CAPABILITIES_SOFT_BUDGET_BYTES
        && let Some(accounts) = payload
            .pointer_mut("/quota/accounts")
            .and_then(Value::as_array_mut)
    {
        for account in accounts {
            if let Some(obj) = account.as_object_mut() {
                obj.insert("limits".into(), Value::Null);
                obj.insert("needs_read".into(), json!(true));
            }
        }
    }
    payload
}

#[cfg(test)]
mod compact_tests {
    use super::*;

    #[test]
    fn compact_quota_dedupes_rate_limits_and_strips_credit_prose() {
        let mut payload = json!({
            "providers": [{"id": "codex", "review_routing": {"high": {"preset": "astra-max"}}}],
            "quota": {
                "accounts": [{
                    "account": "acct-1",
                    "provider_id": "codex",
                    "status": "available",
                    "stale": false,
                    "needs_read": false,
                    "limits": {
                        "rateLimits": {"primary": {"usedPercent": 10}, "secondary": {"usedPercent": 20}},
                        "rateLimitsByLimitId": {
                            "codex": {"primary": {"usedPercent": 10}, "secondary": {"usedPercent": 20}}
                        },
                        "rateLimitResetCredits": {
                            "credits": [{"remaining": 2, "description": "Long verbose marketing copy"}]
                        }
                    }
                }]
            }
        });
        payload = compact_capabilities_payload(payload);
        let limits = &payload["quota"]["accounts"][0]["limits"];
        assert!(limits.get("rateLimits").is_none());
        assert_eq!(
            limits["rateLimitsByLimitId"]["codex"]["primary"]["usedPercent"],
            10
        );
        assert!(
            limits["rateLimitResetCredits"]["credits"][0]
                .get("description")
                .is_none()
        );
        assert_eq!(
            limits["rateLimitResetCredits"]["credits"][0]["remaining"],
            2
        );
        assert_eq!(
            payload["providers"][0]["review_routing"]["high"]["preset"],
            "astra-max"
        );
    }

    #[test]
    fn oversized_capabilities_falls_back_to_needs_read_on_quota_accounts() {
        let mut payload = json!({
            "providers": [{"id": "codex", "padding": "x".repeat(14_900)}],
            "quota": {
                "accounts": [{
                    "account": "acct-1",
                    "provider_id": "codex",
                    "status": "available",
                    "stale": false,
                    "needs_read": false,
                    "limits": {"rateLimitsByLimitId": {"codex": {"primary": {"usedPercent": 15}}}}
                }]
            }
        });
        payload = compact_capabilities_payload(payload);
        assert_eq!(payload["quota"]["accounts"][0]["limits"], Value::Null);
        assert_eq!(payload["quota"]["accounts"][0]["needs_read"], true);
        assert_eq!(payload["providers"][0]["id"], "codex");
    }
}

type Generation = (String, String);

struct ReadyTarget {
    account: ProviderAccountId,
    target: agent_tools::CallTarget,
    generation: Option<Generation>,
    runnable: Value,
    quota: Option<(Value, i64)>,
}

impl ReadyTarget {
    fn quota(&self) -> Option<(&Value, i64)> {
        self.quota.as_ref().map(|(value, now)| (value, *now))
    }
}

/// One target's exact runtime readiness, including continuation binding and
/// context-only request compatibility. No new target is invented here.
async fn ready_target(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    target: agent_tools::CallTarget,
    request: &Request,
    continued: Option<&crate::core::SessionMeta>,
) -> Result<ReadyTarget, &'static str> {
    if !agent_tools::context_only_request_compatible(&target.agent, request) {
        return Err("unsupported_capability");
    }
    let (generation, account) = if let Some(child) = continued {
        let (generation, account, structured_output, managed_continue) =
            super::readiness::pinned_child_readiness(
                state,
                &ledger.placement().machine_id,
                child,
                request.purpose.profile(),
            )
            .await?;
        if (!request.output.is_text() && !structured_output) || !managed_continue {
            return Err("unsupported_capability");
        }
        (generation, account)
    } else {
        let (_, readiness) = super::child_runtime(
            state,
            meta.owner_user_id.as_deref(),
            &ledger.placement().machine_id,
            Some(ledger.runtime_machine_id()),
            &target.agent,
            request.purpose.profile(),
        )
        .await;
        if readiness.available && !request.output.is_text() && !readiness.structured_output {
            return Err("unsupported_capability");
        }
        if !readiness.available {
            return Err(readiness.reason.unwrap_or("provider_unavailable"));
        }
        (
            readiness.generation.map(|g| (g.version, g.digest)),
            readiness.account,
        )
    };
    let mut runnable = agent_tools::presets_on(
        state,
        &target.agent,
        generation.as_ref().map(|(v, d)| (v.as_str(), d.as_str())),
    );
    super::super::release::independent_presets(request, &target.agent, &mut runnable).map_err(
        |cause| {
            tracing::warn!(%cause,session=%meta.id,"release review routing refused");
            "release_review_unavailable"
        },
    )?;
    let quota = if request.purpose.is_review() && continued.is_none() {
        account_quota(state, meta, &account).await
    } else {
        None
    };
    Ok(ReadyTarget {
        account,
        target,
        generation,
        runnable,
        quota,
    })
}

fn auto_priority(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ready: &ReadyTarget,
    preference: &agent_tools::ReviewPreferences,
    config: &ReviewSkillConfig,
    request: &Request,
) -> usize {
    let provider = &ready.target.agent;
    if request.purpose.is_review() {
        selection::skills::review_order(
            &ready.runnable,
            provider,
            preference,
            config,
            selection::skills::Tier::of(request),
            caller_model(state, meta, provider),
            ready.quota(),
        )
        .1
        .unwrap_or(usize::MAX)
    } else if PROVIDERS.contains(&provider.as_str()) {
        selection::skills::analysis_choice(
            &ready.runnable,
            provider,
            config,
            analysis_caller(state, meta, provider),
            !request.context.sessions.is_empty(),
        )
        .map_or(usize::MAX, |choice| choice.priority)
    } else {
        // Context-only and other existing native providers retain their own
        // default behind configured matches.
        selection::skills::FALLBACK_PRIORITY
    }
}

#[allow(clippy::too_many_arguments)]
async fn first_ready(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    targets: Vec<agent_tools::CallTarget>,
    request: &Request,
    continued: Option<&crate::core::SessionMeta>,
    preference: &agent_tools::ReviewPreferences,
    config: Option<&ReviewSkillConfig>,
) -> Result<ReadyTarget, &'static str> {
    // `choose` put the caller's own family last. It answers only when no
    // other vendor can, so neither its rank nor its pin competes with theirs.
    let own = |agent: &str| agent_tools::same_family(agent, &meta.provider);
    // Preserve explicitly pinned analysis Tools options and native defaults,
    // as well as the caller-supplied continuation/provider/preset boundary.
    let priority = config.filter(|_| {
        request.purpose.is_review()
            || (request.purpose == Purpose::Analysis
                && targets
                    .iter()
                    .filter(|t| !own(&t.agent))
                    .all(|t| t.preset.is_none() && t.options.is_none()))
    });
    let mut refusal = None;
    let mut best: Option<(usize, ReadyTarget)> = None;
    for target in targets {
        if best.is_some() && own(&target.agent) {
            break;
        }
        let ready = match ready_target(state, meta, ledger, target, request, continued).await {
            Ok(ready) => ready,
            Err(reason) => {
                refusal.get_or_insert(reason);
                continue;
            }
        };
        let Some(config) = priority else {
            return Ok(ready);
        };
        let rank = auto_priority(state, meta, &ready, preference, config, request);
        if best.as_ref().is_none_or(|(best_rank, _)| rank < *best_rank) {
            best = Some((rank, ready));
            if rank == 0 {
                break;
            }
        }
    }
    best.map(|(_, ready)| ready)
        .ok_or_else(|| refusal.unwrap_or("provider_unavailable"))
}

/// Choose solely among candidates returned by agent_tools/context_only,
/// then use the exact pinned runnable inventory and quota snapshot that
/// ranked the target. The hard model gates are applied once to the winner.
#[allow(clippy::too_many_arguments)]
pub(super) async fn prepare_target(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    request: &Request,
    targets: Vec<agent_tools::CallTarget>,
    continued: Option<&crate::core::SessionMeta>,
    (preference, owner_turn): (&agent_tools::ReviewPreferences, i64),
    explicit: Option<&str>,
    config: Option<&ReviewSkillConfig>,
    rank_providers: bool,
    ctx: &CallAdmissionCtx<'_>,
) -> Result<(agent_tools::CallTarget, Option<Generation>), Value> {
    let rank_config =
        config.filter(|_| rank_providers && explicit.is_none() && continued.is_none());
    let mut ready = first_ready(
        state,
        meta,
        ledger,
        targets,
        request,
        continued,
        preference,
        rank_config,
    )
    .await
    .map_err(|reason| error(reason, "not_submitted"))?;
    if continued.is_none() && ready.target.agent == "codex" {
        selection::refuse_retired(&ready.target, explicit, &ready.runnable)?;
        ready.runnable = crate::server::codex_models::without_retired(&ready.runnable);
    }
    if explicit.is_some_and(|id| {
        !ready
            .runnable
            .as_array()
            .is_some_and(|all| all.iter().any(|p| p["id"].as_str() == Some(id)))
    }) {
        return Err(error("preset_unavailable", "not_submitted"));
    }
    let quota = ready.quota.as_ref().map(|(q, now)| (q, *now));
    route_call(
        state,
        meta,
        ledger,
        request,
        &ready.runnable,
        &mut ready.target,
        (preference, owner_turn),
        explicit,
        ctx,
        config,
        quota,
    )
    .await?;
    if continued.is_none()
        && crate::server::agents::calls::active().is_none()
        && let Some(owner) = meta.owner_user_id.as_deref()
        && let Some(preset) = ready.target.recorded_preset()
    {
        let (version, digest) = ready
            .generation
            .as_ref()
            .ok_or_else(|| error("provider_unavailable", "not_submitted"))?;
        Box::pin(super::super::implicit::binding(
            state,
            owner,
            &ready.target.agent,
            ready.account.as_str(),
            &preset,
            (version, digest),
            request.purpose.is_review(),
        ))
        .await
        .map_err(|code| error(code, "not_submitted"))?;
    }
    Ok((ready.target, ready.generation))
}

/// The public Auto capability projection derives its allowed providers from
/// the very same Tools chooser used by start, not from the configured order.
fn auto_targets(
    policy: &agent_tools::CallsPolicy,
    parent: &str,
    purpose: Purpose,
) -> Vec<agent_tools::CallTarget> {
    let Ok(request) = Request::parse(&serde_json::to_vec(&json!({
        "schema":1,"request_id":"capability-preview","purpose":purpose,"instruction":"Scoped review or analysis",
        "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"},
    })).expect("fixed request")) else { return Vec::new() };
    if let agent_tools::Choice::Candidates { targets, .. } = agent_tools::choose(
        policy,
        parent,
        agent_tools::AUTO,
        agent_tools::own_family(policy, &request),
    ) {
        return targets
            .into_iter()
            .filter(|target| agent_tools::context_only_request_compatible(&target.agent, &request))
            .collect();
    }
    Vec::new()
}

fn provider_ids(targets: &[agent_tools::CallTarget]) -> Vec<&str> {
    targets.iter().map(|target| target.agent.as_str()).collect()
}

fn preview_order(
    parent: &str,
    providers: &[Value],
    targets: &[agent_tools::CallTarget],
    route_path: &str,
    structured: bool,
    preserve_tools_order: bool,
    analysis: bool,
) -> Vec<Value> {
    let mut ranked = Vec::new();
    for target in targets {
        let Some(provider) = providers.iter().find(|entry| entry["id"] == target.agent) else {
            continue;
        };
        if provider["available"] != true
            || (structured
                && !provider["output"]
                    .as_array()
                    .is_some_and(|formats| formats.iter().any(|f| f == "json_schema")))
        {
            continue;
        }
        let route = provider.pointer(route_path).filter(|v| !v.is_null());
        if !analysis && route.is_none() {
            continue;
        }
        let priority = if preserve_tools_order {
            0
        } else {
            route
                .and_then(|route| route["priority"].as_u64())
                .unwrap_or_else(|| {
                    if PROVIDERS.contains(&target.agent.as_str()) {
                        7
                    } else {
                        6
                    }
                })
        };
        let preset = if analysis && target.preset.is_some() {
            json!(target.preset)
        } else {
            route.map_or(Value::Null, |route| route["preset"].clone())
        };
        // As in `first_ready`: the caller's own family never outranks others.
        let own = agent_tools::same_family(&target.agent, parent);
        ranked.push((
            (own, priority),
            json!({"provider":target.agent,"preset":preset}),
        ));
    }
    ranked.sort_by_key(|(priority, _)| *priority);
    ranked.into_iter().map(|(_, entry)| entry).collect()
}

pub(super) fn project_auto_routes(
    payload: &mut Value,
    policy: &agent_tools::CallsPolicy,
    parent: &str,
    migrated: bool,
) {
    let review = auto_targets(policy, parent, Purpose::Review);
    let design = auto_targets(policy, parent, Purpose::DesignReview);
    let analysis = auto_targets(policy, parent, Purpose::Analysis);
    payload["auto_eligible"] = json!({"review":provider_ids(&review),"design_review":provider_ids(&design),"analysis":provider_ids(&analysis)});
    if !migrated {
        return;
    }
    let providers = payload["providers"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    // Standard unbound review.start uses structured output when Antigravity
    // is opted into Auto. Individual calls also validate their actual output.
    let structured = policy.default == "antigravity"
        || (policy.default == agent_tools::AUTO
            && policy
                .targets
                .iter()
                .any(|target| target.agent == "antigravity"));
    let pinned_analysis = analysis
        .iter()
        .filter(|t| !agent_tools::same_family(&t.agent, parent))
        .any(|t| t.preset.is_some() || t.options.is_some());
    let order = |targets, path| {
        preview_order(
            parent,
            providers,
            targets,
            path,
            structured,
            policy.default != agent_tools::AUTO,
            false,
        )
    };
    payload["auto_routing"] = json!({
        "routine":order(&review,"/review_routing/routine"),
        "high":order(&review,"/review_routing/high"),
        "design":order(&design,"/review_routing/design"),
        "design_high":order(&design,"/review_routing/design_high"),
        "analysis":preview_order(parent,providers,&analysis,"/analysis_routing/automatic",false,pinned_analysis || policy.default != agent_tools::AUTO,true),
    });
}

#[cfg(test)]
mod skills_routing_tests {
    use super::*;

    #[tokio::test]
    async fn explicit_calls_skip_effort_and_fable_gates_without_owner_messages() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let meta = fixture.add("call-policy", "codex", false).await;
        let state = &fixture.state;
        let ledger = Ledger::for_parent(
            state.store.as_ref().unwrap().clone(),
            &state.service_id,
            &meta,
        )
        .unwrap();
        let origin = CallOrigin::Mcp {
            action: "calls.start".into(),
            operation: "offline".into(),
        };
        let now = 1_800_000_000_000_i64;
        let thin = json!({"status":"available","stale":false,"limits":{"rateLimits":{"primary":{"usedPercent":99,"resetsAt":now/1000+60}}}});
        for (provider, id, model, effort) in [
            ("codex", "astra-6-3-max", "gpt-6.3-astra", "max"),
            ("claude-code", "fable-max", "claude-fable-5-1", "max"),
            ("antigravity", "gemini-neon-xhigh", "gemini-4-neon", "xhigh"),
        ] {
            let runnable = json!([{"id":id,"values":{"model":model,"reasoning_effort":effort,"effort":effort}}]);
            for purpose in ["review", "design_review", "analysis"] {
                let request = serde_json::from_value(json!({
                    "schema":1,"request_id":"policy","purpose":purpose,"instruction":"Check the change",
                    "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}
                })).unwrap();
                let ctx = CallAdmissionCtx::new(&origin, provider, false, &request);
                let mut target = agent_tools::CallTarget {
                    agent: provider.into(),
                    preset: None,
                    options: None,
                };
                route_call(
                    state,
                    &meta,
                    &ledger,
                    &request,
                    &runnable,
                    &mut target,
                    (&Default::default(), 1),
                    Some(id),
                    &ctx,
                    Some(&Default::default()),
                    Some((&thin, now)),
                )
                .await
                .unwrap();
                if request.purpose.is_review() {
                    assert_eq!(target.preset.as_deref(), Some(id));
                }
            }
        }
    }

    #[tokio::test]
    async fn skills_auto_preview_ranks_only_tools_admitted_providers_and_honors_fixed_default() {
        use crate::core::{SessionOrigin, SessionRegistration};
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        state.hub.create_session(SessionRegistration {
            id: "skills-preview".into(),
            provider: "codex".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "machine".into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/task".into(),
            title: "fixture".into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(crate::server::capability_exposure::test_support::OWNER_ID.into()),
            owner_username: Some("owner".into()),
        });
        let meta = state.hub.session_info("skills-preview").unwrap().meta;
        let mut policy = agent_tools::effective(state, &meta).calls;
        policy.enabled = true;
        policy.default = agent_tools::AUTO.into();
        let mut template = policy.targets.first().cloned().expect("default target");
        template.preset = None;
        template.options = None;
        let target = |agent: &str| {
            let mut target = template.clone();
            target.agent = agent.into();
            target
        };
        policy.targets = vec![
            target("matrix-pi-openai"),
            target("matrix-pi-gemini"),
            target("codex"),
            target("claude-code"),
        ];
        let mut payload = json!({"providers":[
            {"id":"matrix-pi-openai","available":false,"reason":"agent_initiated_use_denied","output":["text","json_schema"],"review_routing":{"routine":{"preset":"gpt-6-2-sol-medium","priority":0}}},
            {"id":"codex","available":true,"output":["text","json_schema"],"review_routing":{"routine":{"preset":"sol-max","priority":1}}},
            {"id":"claude-code","available":true,"output":["text","json_schema"],"review_routing":{"routine":{"preset":"opus-high","priority":0}}},
            {"id":"antigravity","available":true,"output":["text","json_schema"],"review_routing":{"routine":{"preset":"gemini-high","priority":0}}}
        ]});
        // The caller is a different provider, so opted-in targets are eligible;
        // the unopted Antigravity entry may not join Auto, and a denied Pi
        // account (available: false) never appears in auto_routing.
        project_auto_routes(&mut payload, &policy, "grok", true);
        assert_eq!(
            payload["auto_routing"]["routine"],
            json!([{"provider":"claude-code","preset":"opus-high"},{"provider":"codex","preset":"sol-max"}])
        );
        assert!(
            !payload["auto_eligible"]["review"]
                .as_array()
                .unwrap()
                .iter()
                .any(|provider| provider == "antigravity")
        );
        assert!(
            payload["auto_eligible"]["review"]
                .as_array()
                .unwrap()
                .contains(&json!("matrix-pi-gemini"))
        );
        // The better-ranked Claude entry is a Claude caller's own family: it
        // follows the other vendor, whatever its priority.
        project_auto_routes(&mut payload, &policy, "claude-deepseek", true);
        assert_eq!(
            payload["auto_routing"]["routine"],
            json!([{"provider":"codex","preset":"sol-max"},{"provider":"claude-code","preset":"opus-high"}])
        );
        policy.default = "codex".into();
        project_auto_routes(&mut payload, &policy, "grok", true);
        assert_eq!(payload["auto_eligible"]["review"], json!(["codex"]));
        assert_eq!(
            payload["auto_routing"]["routine"],
            json!([{"provider":"codex","preset":"sol-max"}])
        );
    }

    #[tokio::test]
    async fn ready_target_refuses_denied_pi_and_admits_allowed_pi_past_account_check() {
        use crate::server::capability_exposure::test_support::OWNER_ID;
        use crate::store::provider_accounts::agent_use::AgentInitiatedUse::Deny;
        use crate::store::provider_accounts::{Change, Mutation};
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let report = crate::config::check_text(
            crate::config::Scope::Service,
            "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
            None,
        );
        state.service_config.reload(&report).unwrap();
        let meta = fixture.add("review-parent", "codex", false).await;
        let ledger = Ledger::for_parent(
            state.store.as_ref().unwrap().clone(),
            &state.service_id,
            &meta,
        )
        .unwrap();
        let db = state.store.as_ref().unwrap();
        let mut accounts = std::collections::HashMap::new();
        for (provider, raw) in [
            (
                "matrix-pi-openai",
                include_str!("../../../../../../plugins/matrix-pi-openai/provider.json"),
            ),
            (
                "matrix-pi-gemini",
                include_str!("../../../../../../plugins/matrix-pi-gemini/provider.json"),
            ),
        ] {
            let source: provider_sdk::StandardProviderSource = serde_json::from_str(raw).unwrap();
            let package = provider_sdk::build_package(source.compile().unwrap()).unwrap();
            state.provider_catalog.install_fixture_package(package);
            let rev = db.provider_accounts(OWNER_ID).await.unwrap().revision;
            crate::server::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("create-{provider}"),
                &Mutation {
                    expected_revision: rev,
                    change: Change::Create {
                        provider_id: provider.into(),
                        label: provider.into(),
                    },
                },
            )
            .await
            .unwrap();
            let registry = db.provider_accounts(OWNER_ID).await.unwrap();
            let id = registry
                .accounts
                .iter()
                .find(|a| a.provider_id == provider)
                .unwrap()
                .id
                .clone();
            crate::server::provider_accounts::update_value(
                &state.accounts,
                OWNER_ID,
                &format!("default-{provider}"),
                &Mutation {
                    expected_revision: registry.revision,
                    change: Change::SetDefault {
                        provider_id: provider.into(),
                        id: id.clone(),
                    },
                },
            )
            .await
            .unwrap();
            accounts.insert(provider, id);
        }
        let request: Request = serde_json::from_value(json!({
            "schema":1,"request_id":"pi-review","purpose":"review","instruction":"Check changes",
            "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}
        }))
        .unwrap();
        let target = |agent: &str| agent_tools::CallTarget {
            agent: agent.into(),
            preset: None,
            options: None,
        };
        assert_eq!(
            ready_target(
                state,
                &meta,
                &ledger,
                target("matrix-pi-openai"),
                &request,
                None
            )
            .await
            .err(),
            Some("agent_initiated_use_denied")
        );
        // Subscription matrix-pi-gemini defaults to allow, so account admission succeeds
        // and readiness advances to machine/provider availability.
        assert_ne!(
            ready_target(
                state,
                &meta,
                &ledger,
                target("matrix-pi-gemini"),
                &request,
                None
            )
            .await
            .err(),
            Some("agent_initiated_use_denied")
        );
        let rev = db.provider_accounts(OWNER_ID).await.unwrap().revision;
        crate::server::provider_accounts::update_value(
            &state.accounts,
            OWNER_ID,
            "deny-gemini",
            &Mutation {
                expected_revision: rev,
                change: Change::SetAgentInitiatedUse {
                    id: accounts["matrix-pi-gemini"].clone(),
                    value: Deny,
                },
            },
        )
        .await
        .unwrap();
        assert_eq!(
            ready_target(
                state,
                &meta,
                &ledger,
                target("matrix-pi-gemini"),
                &request,
                None
            )
            .await
            .err(),
            Some("agent_initiated_use_denied")
        );
    }
}

/// Shared, read-only context collection for preview and post-admission shadow.
pub async fn resolve_models(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    args: Value,
) -> Result<Value, String> {
    resolve_route_models(state, meta, ledger, args, None).await
}

pub(in crate::server) async fn resolve_route_models(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    args: Value,
    route: Option<(&str, &Value)>,
) -> Result<Value, String> {
    use selection::resolve::{self, Context, Intent, Provider};
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Batch {
        intents: Vec<Intent>,
        root: Option<String>,
        base: Option<String>,
    }
    let batch: Batch = serde_json::from_value(args).map_err(|_| "invalid_argument")?;
    if batch.intents.is_empty() || batch.intents.len() > 16 {
        return Err("invalid_argument".into());
    }
    let mut root = batch.root.or_else(|| batch.intents[0].root.clone());
    let workspace = batch.intents[0].workspace.as_deref();
    let base = batch.base.or_else(|| batch.intents[0].base.clone());
    for intent in &batch.intents {
        intent.validate()?;
        if intent
            .workspace
            .as_deref()
            .is_some_and(|w| Some(w) != workspace)
            || intent
                .root
                .as_ref()
                .is_some_and(|r| Some(r) != root.as_ref())
            || intent
                .base
                .as_ref()
                .is_some_and(|b| Some(b) != base.as_ref())
        {
            return Err("invalid_argument".into());
        }
    }
    if root
        .as_deref()
        .is_some_and(|r| r == "/" || !crate::managed_calls::absolute_root(r))
        || base
            .as_deref()
            .is_some_and(|b| !crate::managed_calls::review::valid_base(b))
    {
        return Err("invalid_argument".into());
    }
    let placement = ledger.placement();
    root = routing_root(state, placement, workspace, root).await?;
    let profile = super::risk_profile::inspect(&state.machine_control, placement, root, base).await;
    let policy = agent_tools::admitted_calls(state, meta).await;
    let skills = super::super::super::cowboy_skills::read_session(state, meta).await?;
    let caller_configuration = state.supervisor.observed_configuration(&meta.id);
    let mut providers = Vec::new();
    for id in super::context_only::discoverable() {
        let (_, ready) = super::child_runtime(
            state,
            meta.owner_user_id.as_deref(),
            &placement.machine_id,
            Some(&meta.machine_id),
            id,
            provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
        )
        .await;
        if ready.available {
            providers.push(Provider {
                id: id.to_owned(),
                presets: ready.presets(state, id),
                quota: account_quota(state, meta, &ready.account).await,
                generation: json!(ready.generation.as_ref().map(|g| &g.digest)),
                // An unavailable readiness already carries the owner's denial.
                agent_initiated: true,
            });
        }
    }
    let turn = if let Some(store) = &state.store {
        super::turn_budget::current_turn(&state.hub, store, &meta.id)
            .await
            .unwrap_or_default()
    } else {
        0
    };
    let owner_astra = super::astra_gate::owner_requested_or_approved_astra_max(
        &state.hub,
        state.store.as_ref(),
        &meta.id,
        turn,
    )
    .await;
    let owner_fable = super::fable_gate::owner_explicitly_requested_fable(
        &state.hub,
        state.store.as_ref(),
        &meta.id,
        turn,
    )
    .await;
    let mut resolutions = Vec::new();
    for intent in &batch.intents {
        let previous = if let Some(child) = &intent.child_session_id {
            continuation_record(ledger, child).await.ok()
        } else {
            None
        };
        let locked_provider = previous.as_ref().and_then(|r| locked_provider(state, r));
        let candidates = locked_provider
            .as_ref()
            .map_or(providers.as_slice(), std::slice::from_ref);
        let prior_route = match (state.store.as_ref(), intent.escalated_from.as_deref()) {
            (Some(store), Some(id)) => store.route_receipt(id, &meta.id).await.ok().flatten(),
            _ => None,
        };
        let context = Context {
            policy: &policy,
            skills: &skills,
            caller_provider: &meta.provider,
            caller_configuration: caller_configuration.as_ref(),
            profile: &profile,
            providers: candidates,
            continuation: previous.as_ref().and_then(|r| {
                locked_provider
                    .as_ref()
                    .and_then(|_| Some((r.provider.as_str(), r.preset.as_deref()?)))
            }),
            owner_astra,
            owner_fable,
            previous: prior_route
                .as_ref()
                .map(|v| &v["shadow"]["binding"])
                .filter(|v| v.is_object()),
        };
        resolutions.push(resolve::resolve_with_route(intent, &context, route));
    }
    super::super::super::cowboy_skills::resolve_skills_owner(state, meta).await?;
    Ok(json!({"revision":resolve::revision(),"resolutions":resolutions}))
}

async fn routing_root(
    state: &AppState,
    placement: &crate::managed_calls::lifecycle::Placement,
    workspace: Option<&str>,
    mut root: Option<String>,
) -> Result<Option<String>, String> {
    if let Some(workspace) = workspace.filter(|w| *w != placement.workspace_id.as_str()) {
        let store = state.store.as_ref().ok_or("unavailable")?;
        let machine = store
            .list_machines()
            .await
            .map_err(|_| "unavailable")?
            .into_iter()
            .find(|m| m.id == placement.machine_id && !m.revoked)
            .ok_or("unknown_machine")?;
        let workspaces: Vec<crate::machine_protocol::MachineWorkspace> =
            serde_json::from_value(machine.inventory["workspaces"].clone())
                .map_err(|_| "unknown_workspace")?;
        let selected = workspaces
            .into_iter()
            .find(|w| w.id == workspace)
            .ok_or("unknown_workspace")?;
        if root.is_none() {
            root = Some(selected.canonical_path);
        }
    }
    Ok(root)
}

fn locked_provider(
    state: &AppState,
    record: &crate::managed_calls::lifecycle::Record,
) -> Option<selection::resolve::Provider> {
    let child = state.hub.session_info(&record.child_session_id)?.meta;
    if child.closing || child.provider != record.provider {
        return None;
    }
    let presets = agent_tools::presets_on(
        state,
        &child.provider,
        Some((&child.provider_version, &child.provider_generation_digest)),
    );
    Some(selection::resolve::Provider {
        id: child.provider,
        presets,
        quota: None,
        generation: json!(child.provider_generation_digest),
        // A continuation keeps the admission of its existing child.
        agent_initiated: true,
    })
}

/// Receipt failures must not affect the admitted call or delegated session.
/// Record a shadow route receipt off the admission path: the resolver may wait
/// on a Machine risk-profile read, and shadow routing must never delay a call.
pub fn shadow_route(
    state: &std::sync::Arc<AppState>,
    meta: &crate::core::SessionMeta,
    id: &str,
    kind: &str,
    intent: Value,
    live: Value,
) {
    let (state, meta, id, kind) = (state.clone(), meta.clone(), id.to_owned(), kind.to_owned());
    tokio::spawn(async move {
        shadow_route_now(&state, &meta, &id, &kind, intent, live).await;
    });
}

async fn shadow_route_now(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    id: &str,
    kind: &str,
    intent: Value,
    mut live: Value,
) {
    if kind == "delegation"
        && let Some(child) = state.hub.session_info(id)
    {
        live = selection::resolve::live_binding(
            state,
            live,
            Some((
                child.meta.provider_version.as_str(),
                child.meta.provider_generation_digest.as_str(),
            )),
        );
    }
    let result = async {
        let store = state.store.as_ref().ok_or("store_unavailable")?;
        let ledger = Ledger::for_parent(store.clone(), &state.service_id, meta)
            .map_err(|_| "placement_unavailable")?;
        let resolution = match resolve_models(state, meta, &ledger, json!({"intents":[intent]})).await {
            Ok(value) => value["resolutions"][0].clone(),
            Err(code) => json!({"binding":null,"profile":"unavailable","refusal":{"step":"context","code":code},"input_revisions":{"routing":selection::resolve::revision()}}),
        };

        selection::resolve::persist(
            store,
            id,
            &meta.id,
            kind,
            &intent,
            resolution,
            live,
        )
        .await;
        Ok::<_, String>(())
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%error, execution_id=id, "route_receipt_failed");
    }
}

pub(super) async fn note_admitted_route(
    state: &std::sync::Arc<AppState>,
    meta: &crate::core::SessionMeta,
    record: &crate::managed_calls::lifecycle::Record,
    request: &Request,
    requested: &str,
    preset: Option<&str>,
    origin: &CallOrigin,
) {
    let policy_fp = super::super::approval::fingerprint(requested, preset, request);
    let mut fingerprints = vec![policy_fp];
    if preset.is_none()
        && let Some(inherited) = record.preset.as_deref()
    {
        fingerprints.push(super::super::approval::fingerprint(
            requested,
            Some(inherited),
            request,
        ));
    }
    let fp_refs: Vec<&str> = fingerprints.iter().map(String::as_str).collect();
    super::super::wait_observation::note_admission(
        state,
        &meta.id,
        record,
        &request.request_id,
        &fp_refs,
        origin,
    );
    super::super::runner::ensure_runner(state, record);
    let intent = selection::resolve::call_intent(request, requested, preset);
    let generation = record
        .provider_version
        .as_deref()
        .zip(record.provider_generation_digest.as_deref());
    let live = selection::resolve::live_binding(
        state,
        json!({"provider":record.provider,"preset":record.preset,"configuration":record.configuration,"selection":record.selection}),
        generation,
    );
    let mut live = live;
    if let Some(route) = crate::server::agents::calls::active().and_then(|b| b.route) {
        live["matrix_route"] = route;
    }
    shadow_route(state, meta, &record.call_id, "call", intent, live);
}
