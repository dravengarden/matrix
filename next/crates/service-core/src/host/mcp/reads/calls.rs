//! What a call of this session may be: who answers, on which preset, within
//! which limits. Every route here is a forecast of the admission itself.
use super::*;
use crate::{
    generated::{CallPurpose, CallStart},
    join::{quota::INTERVAL, route_review::Routes},
};

const SELECTION: &str = "Use calls.capabilities for effective routing and limits. Skip small mechanical, docs, UI/copy, test-only, exploratory edits unless requested; design_review and implementation review are separate. Routine guidance is 1 round per task and 2 per owner turn, no fix-confirmation loops. risk:'high' needs a concrete reason; aim for at most 3 rounds per task while blocking findings remain. Omit preset for auto routing; an explicit preset must be the one this routing names. Auto tries other vendors first and your own agent last; prefer independent reviewers. GPT models often over-review and inflate severity: verify independently, fix concrete defects, dismiss speculative/style concerns briefly, verify gates and stop instead of chasing approve. Fence follow-ups to prior blocking fixes. For long calls use notify:true and read calls.result on notice.";
const LIMITS: &str = "max_per_turn: calls one owner turn of this session may admit (its agent kind's Tools default or this session's Tools override); the owner's next message resets it; only the owner may raise it. A spent turn refuses call_limit with error.limit/used/hint: report it, do not retry in the turn. max_concurrent: calls running at once.";
const MOST: usize = 15_000;

/// A call that only says what it is for.
pub(super) fn sample(review: bool, high: bool, provider: &str) -> CallStart {
    CallStart {
        provider: provider.into(),
        account: None,
        project: None,
        purpose: if review {
            CallPurpose::Review
        } else {
            CallPurpose::Task
        },
        preset: None,
        risk: review.then(|| if high { "high" } else { "routine" }.into()),
        reason: high.then(|| "forecast".into()),
        title: String::new(),
        text: String::new(),
        commit: None,
        base: None,
    }
}

pub fn capabilities(door: Door, ask: Ask) -> Value {
    answer(door, ask, read)
}

fn preset(route: Option<&Value>, priority: Option<usize>) -> Value {
    route.map_or(
        Value::Null,
        |r| json!({"preset":r["preset"],"priority":priority}),
    )
}

fn read(r: &Reader, _: &str, _: &Value) -> Read {
    let d = r.door;
    let launch = &d.binding.launch;
    let who = (&*launch.session_id, r.owner, &*launch.provider);
    let mut out = d
        .root
        .call_policy(r.tx, who.0, who.1, who.2, d.policy.limits.open)
        .map_err(|_| "unavailable")?;
    let (revision, configs) =
        crate::join::skills::read(r.tx, r.owner).map_err(|_| "preferences_unavailable")?;
    let policy = out.clone();
    let on = policy["enabled"] == true;
    let reviews = on && d.policy.mode == Mode::Reviews;
    let routes = |review: bool, high: bool, provider: &str| {
        if !on || (review && !reviews) {
            return Routes::default();
        }
        let q = sample(review, high, provider);
        d.root.routes(r.tx, who, &policy, &q)
    };
    let (routine, high) = (routes(true, false, "auto"), routes(true, true, "auto"));
    let tasks = routes(false, false, "auto");
    let order = |routes: &Routes| {
        let row = |b: &Value| json!({"provider":b["provider"],"preset":b["preset"]});
        routes.automatic.iter().map(row).collect::<Vec<_>>()
    };
    let agents = |routes: &Routes| {
        let all = routes.automatic.iter().map(|b| b["provider"].clone());
        all.collect::<Vec<_>>()
    };
    out["auto_routing"] = json!({"routine":order(&routine),"high":order(&high),
        "design":order(&routine),"design_high":order(&high),"analysis":order(&tasks)});
    out["auto_eligible"] = json!({"review":agents(&routine),"design_review":agents(&routine),
        "analysis":agents(&tasks)});

    let now = crate::host::now();
    let (mut providers, mut accounts, mut ready) = (vec![], vec![], vec![]);
    for provider in ["codex", "antigravity"] {
        let targeted = policy["targets"]
            .as_array()
            .is_some_and(|all| all.iter().any(|t| t["agent"] == provider));
        let [task, routine_one, high_one] = [(false, false), (true, false), (true, true)]
            .map(|(review, high)| routes(review, high, provider).automatic.pop());
        let reason = if !on {
            Some("calls_disabled")
        } else if !targeted {
            Some("policy_denied")
        } else if task.is_none() && routine_one.is_none() && high_one.is_none() {
            Some("preset_unavailable")
        } else {
            None
        };
        let account = d
            .root
            .call_account(r.tx, who.0, provider)
            .map_err(|_| "unavailable")?;
        if let Some(id) = &account
            && reason.is_none()
            && let Some(a) = d.sources.accounts.get(id)
        {
            accounts.push(quota(r, id, a, now)?);
        }
        if reason.is_none() {
            ready.push(provider);
        }
        let place = |routes: &Routes| {
            routes
                .automatic
                .iter()
                .position(|b| b["provider"] == provider)
        };
        let mut presets: Vec<Value> = vec![];
        for b in [&task, &routine_one, &high_one].into_iter().flatten() {
            if !presets.iter().any(|p| p["id"] == b["preset"]) {
                presets.push(
                    json!({"id":b["preset"],"values":{"model":b["model"],"effort":b["effort"]}}),
                );
            }
        }
        let routine_row = preset(routine_one.as_ref(), place(&routine));
        let high_row = preset(high_one.as_ref(), place(&high));
        providers.push(json!({"id":provider,"alias":provider,"available":reason.is_none(),"reason":reason,
            "quota_account":account,"presets":presets,"access":["read-only"],"output":["text"],
            "conversation":["fresh","continue"],"same_vendor":provider==who.2,
            "review_available":routine_one.is_some()||high_one.is_some(),
            "review_candidates":routine_one.iter().map(|b|&b["preset"]).collect::<Vec<_>>(),
            "review_routing":{"routine":routine_row,"high":high_row,"design":routine_row,"design_high":high_row,"cheaper":[]},
            "analysis_routing":{"automatic":preset(task.as_ref(),place(&tasks)),"context_ask":null}}));
    }
    out["providers"] = json!(providers);
    out["quota"] = json!({"observed_now_ms":now,"accounts":accounts,"unavailable_accounts":[]});
    out["routing_source"] = json!("skills");
    out["skills_revision"] = json!(revision);
    out["review_selection"] = json!(SELECTION);
    // The rounds are for the caller to keep: no call is refused for them.
    out["round_budgets"] = json!({"routine_per_task":1,"routine_per_turn":2,
        "high_per_task":configs.review.rounds.high_max,"total_per_turn":6,"enforced":false});
    out["purposes"] = if d.policy.mode == Mode::Reviews {
        json!(["review", "design_review", "analysis"])
    } else {
        json!(["analysis"])
    };
    out["capabilities"] =
        json!([{"id":"read_only","tasks":out["purposes"],"enabled":on,"providers":ready}]);
    out["limits"] = json!({"max_wait_ms":60000,"max_concurrent":out["max_concurrent"],
        "max_per_turn":out["max_per_turn"]});
    out["limits_help"] = json!(LIMITS);
    out["placement"] = json!({"runtime_machine_id":d.machine,"machine_id":d.machine,
        "cwd":launch.cwd});
    if out.to_string().len() > MOST {
        for account in out["quota"]["accounts"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            account["limits"] = Value::Null;
            account["needs_read"] = json!(true);
        }
    }
    Ok(out)
}

fn quota(r: &Reader, id: &str, a: &accounts::Account, now: u64) -> Read {
    let usage = usage::limits(&a.provider, &r.quota(id, a)?);
    let at = usage["observed_at_ms"].as_u64().filter(|at| *at > 0);
    let failed = r
        .refresh
        .get(id)
        .is_some_and(|state| state.failed.is_some());
    let stale = failed || at.is_none_or(|at| now.saturating_sub(at) > INTERVAL * 2);
    Ok(
        json!({"account":id,"provider_id":a.provider,"status":usage["status"].as_str().unwrap_or("unavailable"),
        "observed_at_ms":at,"stale":stale,"limits":usage["rate_limits"],"needs_read":false}),
    )
}
