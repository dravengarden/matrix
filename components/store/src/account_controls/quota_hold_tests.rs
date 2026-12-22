use super::super::{gate as limit_gate, hold_after_expiry};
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
fn holds_match_the_provider_pack_vectors() {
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

fn input<'a>(
    control: Option<&'a Control>,
    quota_group: Option<&'a str>,
    now_ms: i64,
) -> GateInput<'a> {
    GateInput {
        admitted: true,
        control,
        quota_group,
        now_ms,
    }
}

fn limited(control: Option<&Control>, group: Option<&str>, now_ms: i64) -> Gate {
    limit_gate(&input(control, group, now_ms))
}

const GROUPS: [Option<&str>; 3] = [Some(GEMINI_GROUP), Some(CLAUDE_GPT_GROUP), None];

/// Every sequence of refusals, dispatches and waits up to `depth`, with the
/// durable limit and independent holds side by side.
fn explore(limit: Option<Control>, holds: &QuotaHolds, now: i64, depth: u32, admits: &mut u32) {
    for group in GROUPS {
        let decision = limited(limit.as_ref(), group, now);
        let held = holds.held_until(group, now);
        // The gate by holds parks exactly while a hold of the group runs.
        let by_holds = gate(&input(limit.as_ref(), group, now), holds);
        assert_eq!(matches!(by_holds, Gate::Park(_)), held.is_some());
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
        if limited(limit.as_ref(), group, now)
            == (Gate::Proceed {
                clears_rate_limit: true,
            })
        {
            let mut next = holds.clone();
            next.settle_with_usage(None, None, now);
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
    holds.settle_with_usage(Some(GEMINI_GROUP), Some(&limits), HOUR);
    assert_eq!(holds.account_wide, None);
    assert_eq!(holds.held_until(Some(GEMINI_GROUP), HOUR), Some(2 * HOUR));
    assert_eq!(
        holds.held_until(Some(CLAUDE_GPT_GROUP), HOUR),
        Some(3 * HOUR)
    );
    // Recovery settles only the ended group.
    holds.settle_with_usage(None, None, 2 * HOUR);
    assert_eq!(holds.held_until(Some(GEMINI_GROUP), 2 * HOUR), None);
    assert_eq!(holds.held_until(None, 2 * HOUR), Some(3 * HOUR));
}

#[test]
fn a_dispatch_settles_only_the_holds_it_depends_on() {
    let mut holds = QuotaHolds::default();
    holds.record(Some(GEMINI_GROUP), 0, Some(HOUR));
    holds.record(Some(CLAUDE_GPT_GROUP), 0, Some(HOUR));
    let settled = holds.settle_with_usage(Some(CLAUDE_GPT_GROUP), None, HOUR);
    assert_eq!(settled.len(), 1);
    assert!(!holds.probe_due(Some(CLAUDE_GPT_GROUP), HOUR));
    assert!(holds.probe_due(Some(GEMINI_GROUP), HOUR));
}

#[test]
fn a_parked_dispatch_names_the_hold_it_waits_for() {
    let wide = control("rate_limited", 3 * HOUR, 2);
    let mut holds = QuotaHolds::default();
    holds.record(Some(GEMINI_GROUP), 0, Some(2 * HOUR));
    holds.record(Some(CLAUDE_GPT_GROUP), 0, Some(3 * HOUR));
    let reason = |group, now, holds: &QuotaHolds| match gate(&input(Some(&wide), group, now), holds)
    {
        Gate::Park(reason) => reason,
        Gate::Proceed { .. } => panic!("expected a wait"),
    };
    let gemini = reason(Some(GEMINI_GROUP), 0, &holds);
    assert!(gemini.contains("Gemini quota") && gemini.contains("02:00"));
    let claude = reason(Some(CLAUDE_GPT_GROUP), 0, &holds);
    assert!(claude.contains("Claude and GPT quota") && claude.contains("03:00"));
    // An unknown model waits for the hold that ends last.
    assert_eq!(reason(None, 0, &holds), claude);
    assert!(revival_allowed(true, Some(&wide), &holds, 0).is_ok());
    holds.record(None, 0, Some(HOUR));
    let every = reason(Some(GEMINI_GROUP), 0, &holds);
    assert!(every.contains("account is rate-limited") && every.contains("01:00"));
    assert!(revival_allowed(true, Some(&wide), &holds, 0).is_err());
    assert!(revival_allowed(true, Some(&wide), &holds, HOUR).is_ok());
}

#[test]
fn every_other_account_state_and_admission_come_before_holds() {
    let holds = QuotaHolds::default();
    for state in AccountState::ALL {
        let mut record = control("rate_limited", HOUR, 1);
        record.state = state;
        let mut asked = input(Some(&record), Some(GEMINI_GROUP), 0);
        let free = matches!(gate(&asked, &holds), Gate::Proceed { .. });
        assert_eq!(
            free,
            matches!(state, AccountState::Ok | AccountState::RateLimited)
        );
        assert_eq!(
            revival_allowed(true, Some(&record), &holds, 0).is_ok(),
            free
        );
        asked.admitted = false;
        assert_eq!(gate(&asked, &holds), limit_gate(&asked));
    }
}

#[test]
fn an_extension_the_limit_does_not_cover_is_written_like_a_refusal() {
    let extended = |group: Option<&str>| Settlement {
        group: group.map(str::to_owned),
        reset_ms: Some(5 * HOUR),
    };
    let gemini = [extended(Some(GEMINI_GROUP))];
    let mut record = control("rate_limited", 2 * HOUR, 1);
    assert_eq!(uncovered(&record, &gemini, 0), None);
    record.reason = "rate_limited:gemini".into();
    assert_eq!(uncovered(&record, &gemini, 0), None);
    record.reason = "rate_limited:claude_gpt".into();
    let widened = Some(("rate_limited".to_owned(), Some(5 * HOUR)));
    assert_eq!(uncovered(&record, &gemini, 0), widened);
    record.state = AccountState::Ok;
    let scoped = Some(("rate_limited:gemini".to_owned(), Some(5 * HOUR)));
    assert_eq!(uncovered(&record, &gemini, 0), scoped);
    let recovered = [Settlement {
        group: Some(GEMINI_GROUP.into()),
        reset_ms: None,
    }];
    assert_eq!(uncovered(&record, &recovered, 0), None);
    // Matches what the limit's own expiry check writes for one group.
    let limits = serde_json::json!({"rateLimitsByLimitId": {"g": {"limitName": "Gemini Models",
        "primary": {"usedPercent": 100, "resetsAt": 5 * HOUR / 1000}}}});
    assert_eq!(
        hold_after_expiry(Some(GEMINI_GROUP), Some(&limits), 0),
        Some(("rate_limited:gemini".into(), 5 * HOUR))
    );
}

#[test]
fn a_widened_limit_found_at_startup_decides_until_it_is_gone() {
    let mut known = KnownHolds::default();
    assert_eq!(
        known.current("a", Some(&control("rate_limited", HOUR, 1))),
        None
    );
    let scoped = control("rate_limited:claude_gpt", HOUR, 2);
    let holds = known.current("a", Some(&scoped)).unwrap();
    assert_eq!(holds.groups["claude_gpt"], HOUR);
    let asked = input(Some(&scoped), Some(CLAUDE_GPT_GROUP), 0);
    let limit = limit_gate(&asked);
    let compared = known.compare("a", "s", &asked, &limit).unwrap();
    assert_eq!(compared.outcome, Outcome::Agree);
    assert_eq!(compared.held_until_ms, Some(HOUR));
    // A parked session that asks again reports nothing new.
    assert_eq!(known.compare("a", "s", &asked, &limit), None);
}

#[test]
fn holds_decide_only_for_the_revision_they_account_for() {
    let mut known = KnownHolds::default();
    known.current("a", None);
    known.record("a", Some(GEMINI_GROUP), 0, Some(HOUR), 1);
    known.record("a", Some(CLAUDE_GPT_GROUP), 0, Some(2 * HOUR), 2);
    let kept = known.holds("a").cloned();
    let widened = |revision| control("rate_limited", 2 * HOUR, revision);
    // A reader with an older view still sees the newer holds.
    assert_eq!(known.current("a", Some(&widened(1))).cloned(), kept);
    // A write in progress shows its record before its holds.
    known.begin_write("a", Some(&widened(2)));
    assert_eq!(known.current("a", Some(&widened(3))).cloned(), kept);
    known.advance("a", 2, 3);
    known.end_write("a");
    assert_eq!(known.current("a", Some(&widened(3))).cloned(), kept);
    // A record that moved on without them is no longer explained.
    assert_eq!(known.current("a", Some(&widened(4))), None);
}

#[test]
fn an_actors_holds_are_restored_only_at_their_own_revision() {
    let mut kept = QuotaHolds::default();
    kept.record(Some(GEMINI_GROUP), 0, Some(2 * HOUR));
    // The refusal that widened the limit ends earlier, so the limit's end
    // cannot show that an actor missed it.
    let widened = control("rate_limited", 2 * HOUR, 2);
    let mut known = KnownHolds::default();
    assert!(!known.restore("a", &widened, kept.clone(), 1));
    kept.record(Some(CLAUDE_GPT_GROUP), 0, Some(HOUR));
    assert!(!known.restore("a", &widened, QuotaHolds::default(), 2));
    assert!(known.restore("a", &widened, kept.clone(), 2));
    assert_eq!(known.current("a", Some(&widened)), Some(&kept));
    let asked = input(Some(&widened), Some(CLAUDE_GPT_GROUP), HOUR);
    let compared = known.compare("a", "s", &asked, &limit_gate(&asked));
    let compared = compared.unwrap();
    assert_eq!(compared.outcome, Outcome::HoldsAdmit);
    assert!(compared.probe_due);
    // Holds read from the record give way to the actor's; changed ones never.
    let scoped = control("rate_limited:gemini", 2 * HOUR, 5);
    known.current("b", Some(&scoped));
    assert!(known.restore("b", &scoped, kept.clone(), 5));
    assert!(!known.restore("b", &scoped, kept, 5));
}
