use super::super::{GateInput, gate, merge_rate_limit, rate_limit_reason};
use super::*;
use serde::Deserialize;

const HOUR: i64 = 3_600_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Vector {
    name: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
enum Step {
    #[serde(rename_all = "camelCase")]
    Refuse {
        group: Option<String>,
        now_ms: i64,
        reset_ms: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Settle {
        group: Option<String>,
        now_ms: i64,
        exhausted: bool,
        reset_ms: Option<i64>,
    },
    #[serde(rename_all = "camelCase")]
    Dispatch {
        group: Option<String>,
        now_ms: i64,
        held_until_ms: Option<i64>,
    },
}

#[test]
fn shadow_holds_match_the_provider_pack_vectors() {
    let vectors: Vec<Vector> = serde_json::from_str(include_str!(
        "../../../../contracts/actor-sdk-v1/provider-packs/quota-hold-vectors.json"
    ))
    .unwrap();
    assert!(!vectors.is_empty());
    for Vector { name, steps } in vectors {
        let mut holds = QuotaHolds::default();
        for (index, step) in steps.into_iter().enumerate() {
            match step {
                Step::Refuse {
                    group,
                    now_ms,
                    reset_ms,
                } => holds.record(group.as_deref(), now_ms, reset_ms),
                Step::Settle {
                    group,
                    now_ms,
                    exhausted,
                    reset_ms,
                } => holds.settle(group.as_deref(), now_ms, exhausted.then_some(reset_ms)),
                Step::Dispatch {
                    group,
                    now_ms,
                    held_until_ms,
                } => assert_eq!(
                    holds.held_until(group.as_deref(), now_ms),
                    held_until_ms,
                    "{name}, step {index}"
                ),
            }
        }
    }
}

fn control(reason: &str, until_ms: i64, revision: i64) -> Control {
    Control {
        account_id: "a".into(),
        owner_user_id: "owner".into(),
        provider_id: "antigravity".into(),
        state: AccountState::RateLimited,
        reason: reason.into(),
        until_ms: Some(until_ms),
        updated_at_ms: 0,
        revision,
    }
}

fn enforced(control: Option<&Control>, group: Option<&str>, now_ms: i64) -> Gate {
    gate(&GateInput {
        admitted: true,
        control,
        quota_group: group,
        now_ms,
    })
}

const GROUPS: [Option<&str>; 3] = [Some(GEMINI_GROUP), Some(CLAUDE_GPT_GROUP), None];

/// Every sequence of refusals, dispatches and waits up to `depth`, with the
/// enforced policy and the shadow side by side.
fn explore(limit: Option<Control>, holds: &QuotaHolds, now: i64, depth: u32, admits: &mut u32) {
    for group in GROUPS {
        let decision = enforced(limit.as_ref(), group, now);
        let held = holds.held_until(group, now);
        match decision {
            Gate::Proceed { .. } => assert_eq!(held, None, "{limit:?} {holds:?} {group:?} {now}"),
            Gate::Park(_) if held.is_none() => {
                // Only the widening rule may park what independent holds run.
                let limit = limit.as_ref().unwrap();
                assert_eq!(rate_limit_scope(&limit.reason), None, "{holds:?} {now}");
                *admits += 1;
            }
            Gate::Park(_) => {}
        }
    }
    if depth == 0 {
        return;
    }
    explore(limit.clone(), holds, now + HOUR, depth - 1, admits);
    for group in GROUPS {
        for hours in [1, 2, 3] {
            let until = now + hours * HOUR;
            let reason = rate_limit_reason(group);
            let (reason, until_ms) = match &limit {
                Some(limit) => {
                    merge_rate_limit((&limit.reason, limit.until_ms), (&reason, Some(until)), now)
                }
                None => (reason, Some(until)),
            };
            let mut next = holds.clone();
            next.record(group, now, Some(until));
            let next_limit = control(&reason, until_ms.unwrap(), 1);
            explore(Some(next_limit), &next, now, depth - 1, admits);
        }
        if enforced(limit.as_ref(), group, now)
            == (Gate::Proceed {
                clears_rate_limit: true,
            })
        {
            let mut next = holds.clone();
            next.settle_with_usage(None, now);
            explore(None, &next, now, depth - 1, admits);
        }
    }
}

#[test]
fn independent_holds_only_ever_admit_what_widening_parks() {
    let mut admits = 0;
    explore(None, &QuotaHolds::default(), 0, 4, &mut admits);
    assert!(admits > 0);
}

#[test]
fn an_ended_account_wide_hold_leaves_one_hold_per_exhausted_group() {
    let limits = serde_json::json!({"rateLimitsByLimitId": {
        "g": {"limitName": "Gemini Models", "primary": {"usedPercent": 100, "resetsAt": 7200}},
        "c": {"limitName": "Claude and GPT models", "primary": {"usedPercent": 100, "resetsAt": 10800}},
    }});
    let mut holds = QuotaHolds::default();
    holds.record(None, 0, Some(HOUR));
    assert!(holds.probe_due(Some(GEMINI_GROUP), HOUR));
    holds.settle_with_usage(Some(&limits), HOUR);
    assert_eq!(holds.account_wide, None);
    assert_eq!(holds.held_until(Some(GEMINI_GROUP), HOUR), Some(2 * HOUR));
    assert_eq!(
        holds.held_until(Some(CLAUDE_GPT_GROUP), HOUR),
        Some(3 * HOUR)
    );
    // Recovery settles only the ended group.
    holds.settle_with_usage(None, 2 * HOUR);
    assert_eq!(holds.held_until(Some(GEMINI_GROUP), 2 * HOUR), None);
    assert_eq!(holds.held_until(None, 2 * HOUR), Some(3 * HOUR));
}

#[test]
fn a_widened_limit_found_at_startup_is_not_compared_until_it_is_gone() {
    let mut shadow = Shadow::default();
    let mut compare = |control: &Control, group| {
        let gate = enforced(Some(control), group, 0);
        shadow.compare("a", "s", Some(control), group, &gate, 0)
    };
    assert_eq!(
        compare(&control("rate_limited", HOUR, 1), Some(GEMINI_GROUP)),
        None
    );
    let scoped = control("rate_limited:claude_gpt", HOUR, 2);
    let compared = compare(&scoped, Some(CLAUDE_GPT_GROUP)).unwrap();
    assert_eq!(compared.outcome, Outcome::Agree);
    assert_eq!(compared.held_until_ms, Some(HOUR));
    // A parked session that asks again reports nothing new.
    assert_eq!(compare(&scoped, Some(CLAUDE_GPT_GROUP)), None);
}

#[test]
fn an_actors_holds_restore_a_widened_limit_only_at_its_own_revision() {
    let mut kept = QuotaHolds::default();
    kept.record(Some(GEMINI_GROUP), 0, Some(2 * HOUR));
    // The refusal that widened the limit ends earlier, so the enforced end
    // cannot show that an actor missed it.
    let widened = control("rate_limited", 2 * HOUR, 2);
    let mut shadow = Shadow::default();
    assert!(!shadow.restore("a", &widened, kept.clone(), 1));
    kept.record(Some(CLAUDE_GPT_GROUP), 0, Some(HOUR));
    assert!(!shadow.restore("a", &widened, QuotaHolds::default(), 2));
    assert!(shadow.restore("a", &widened, kept.clone(), 2));
    assert_eq!(shadow.holds("a"), Some(&kept));
    let group = Some(CLAUDE_GPT_GROUP);
    let gate = enforced(Some(&widened), group, HOUR);
    let compared = shadow.compare("a", "s", Some(&widened), group, &gate, HOUR);
    let compared = compared.unwrap();
    assert_eq!(compared.outcome, Outcome::ShadowAdmits);
    assert!(compared.probe_due);
}
