//! What an account's records say about its quota: whether a dispatch waits for
//! it, and what an ended limit becomes. Pure rules over the stored control,
//! the known holds and one usage reading; the callers read those and write the
//! result. A usage reading can only extend a limit that has ended. It never
//! ends or shortens one that runs, and a missing or old one says nothing.

use super::quota_hold::QuotaHolds;
use super::{AccountState, Control, hold_after_expiry, rate_limit_applies, rate_limit_scope};
use serde_json::Value;

/// The reason of an `ok` state entered because a rate limit ran out.
pub const RATE_LIMIT_ENDED: &str = "rate_limit_ended";

/// The scope (`None`: account-wide) and end of the quota outage a dispatch of
/// `group` waits for. `holds` are the account's independent holds when they
/// decide; without them its stored limit does. A state that stops the
/// account's units is no quota outage, whatever the holds say.
#[must_use]
pub fn held<'a>(
    control: Option<&'a Control>,
    holds: Option<&'a QuotaHolds>,
    group: Option<&str>,
    now_ms: i64,
) -> Option<(Option<&'a str>, i64)> {
    if control.is_some_and(|control| control.state.stops_units()) {
        return None;
    }
    if let Some(holds) = holds {
        return holds.held_by(group, now_ms);
    }
    let control = control.filter(|control| control.state == AccountState::RateLimited)?;
    let until = control.until_ms.filter(|until| *until > now_ms)?;
    let scope = rate_limit_scope(&control.reason);
    rate_limit_applies(scope, group).then_some((scope, until))
}

/// Whether the account is in a state other than `ok` or a quota limit.
#[must_use]
pub fn is_stopped(control: Option<&Control>) -> bool {
    control.is_some_and(|control| {
        !matches!(control.state, AccountState::Ok | AccountState::RateLimited)
    })
}

/// Whether the account's units are stopped, or a quota limit of it runs.
/// `held` says that one of its independent holds does.
#[must_use]
pub fn has_active_issue(control: &Control, held: bool, now_ms: i64) -> bool {
    control.state.stops_units()
        || held
        || (control.state == AccountState::RateLimited
            && control.until_ms.is_some_and(|until| until > now_ms))
}

/// What the ended limit of `control` becomes at the first dispatch after it:
/// limited again until the reset of a group `rate_limits` shows used up,
/// otherwise `ok`.
#[must_use]
pub fn after_expiry(
    control: &Control,
    rate_limits: Option<&Value>,
    now_ms: i64,
) -> (AccountState, String, Option<i64>) {
    hold_after_expiry(rate_limit_scope(&control.reason), rate_limits, now_ms).map_or_else(
        || (AccountState::Ok, RATE_LIMIT_ENDED.to_owned(), None),
        |(reason, until)| (AccountState::RateLimited, reason, Some(until)),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{CLAUDE_GPT_GROUP, GEMINI_GROUP, rate_limit_reason};
    use super::*;
    use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};
    use serde_json::json;

    const NOW: i64 = 1_797_724_800_000;
    const GROUPS: [Option<&str>; 4] = [
        None,
        Some(GEMINI_GROUP),
        Some(CLAUDE_GPT_GROUP),
        Some("other"),
    ];

    fn near(random: &mut StdRng) -> i64 {
        NOW + random.gen_range(-2..=2)
    }

    fn random_control(random: &mut StdRng) -> Control {
        let reason = ["", "rate_limited", "owner_clear", "rate_limited:"]
            .into_iter()
            .map(str::to_owned)
            .chain(GROUPS.map(rate_limit_reason))
            .collect::<Vec<_>>()
            .choose(random)
            .unwrap()
            .clone();
        Control {
            state: *AccountState::ALL.choose(random).unwrap(),
            reason,
            until_ms: random.gen_bool(0.8).then(|| near(random)),
            ..control()
        }
    }

    fn control() -> Control {
        serde_json::from_value(json!({
            "account_id": "a", "owner_user_id": "o", "provider_id": "claude-code",
            "state": "ok", "reason": "", "until_ms": null, "revision": 1,
            "updated_at_ms": 1,
        }))
        .unwrap()
    }

    fn random_holds(random: &mut StdRng) -> Option<QuotaHolds> {
        if random.gen_bool(0.5) {
            return None;
        }
        let mut holds = QuotaHolds::default();
        for group in GROUPS.into_iter().flatten() {
            if random.gen_bool(0.4) {
                holds.groups.insert(group.to_owned(), near(random));
            }
        }
        if random.gen_bool(0.3) {
            holds.account_wide = Some(near(random));
        }
        Some(holds)
    }

    /// The decision as it stood in the Controller, copied unchanged but for
    /// the way it returns the answer.
    fn inspect_in_controller(
        control: Option<Control>,
        holds: Option<&QuotaHolds>,
        group: Option<&str>,
        now_ms: i64,
    ) -> Option<(Option<String>, i64)> {
        if control.as_ref().is_some_and(|c| c.state.stops_units()) {
            return None;
        }
        if let Some(holds) = holds {
            if let Some((scope, until)) = holds.held_by(group, now_ms) {
                return Some((scope.map(str::to_owned), until));
            }
            return None;
        }
        if let Some(control) = control.filter(|c| c.state == AccountState::RateLimited)
            && let Some(until) = control.until_ms.filter(|until| *until > now_ms)
        {
            let scope = rate_limit_scope(&control.reason);
            if rate_limit_applies(scope, group) {
                return Some((scope.map(str::to_owned), until));
            }
        }
        None
    }

    fn issue_in_controller(control: &Control, held: bool, now_ms: i64) -> bool {
        if control.state.stops_units() {
            return true;
        }
        if held {
            return true;
        }
        control.state == AccountState::RateLimited
            && control.until_ms.is_some_and(|until| until > now_ms)
    }

    #[test]
    fn an_outage_is_decided_as_the_controller_did() {
        let mut random = StdRng::seed_from_u64(1);
        let (mut waiting, mut free) = (0, 0);
        for _ in 0..200_000 {
            let control = random.gen_bool(0.9).then(|| random_control(&mut random));
            let holds = random_holds(&mut random);
            let group = *GROUPS.choose(&mut random).unwrap();
            let new = held(control.as_ref(), holds.as_ref(), group, NOW);
            let new = new.map(|(scope, until)| (scope.map(str::to_owned), until));
            let old = inspect_in_controller(control.clone(), holds.as_ref(), group, NOW);
            assert_eq!(new, old, "{control:?} {holds:?} {group:?}");
            if new.is_some() {
                waiting += 1;
            } else {
                free += 1;
            }
            assert_eq!(
                is_stopped(control.as_ref()),
                control.as_ref().is_some_and(|c| !matches!(
                    c.state,
                    AccountState::Ok | AccountState::RateLimited
                ))
            );
            if let Some(control) = control {
                let held = random.gen_bool(0.5);
                assert_eq!(
                    has_active_issue(&control, held, NOW),
                    issue_in_controller(&control, held, NOW)
                );
            }
        }
        assert!(waiting > 10_000 && free > 10_000);
    }

    /// One window per group: used up or not, with its reset in seconds.
    fn reading(windows: [(bool, i64); 2]) -> Value {
        let bucket = |name: &str, (used_up, reset): (bool, i64)| {
            json!({"limitName": name, "primary": {
                "usedPercent": if used_up { 100 } else { 40 }, "resetsAt": reset,
            }})
        };
        json!({"rateLimitsByLimitId": {
            "g": bucket("Gemini Models", windows[0]),
            "c": bucket("Claude and GPT models", windows[1]),
        }})
    }

    #[test]
    fn an_ended_limit_is_settled_as_the_controller_did() {
        let mut random = StdRng::seed_from_u64(2);
        let (mut extended, mut ended) = (0, 0);
        for _ in 0..200_000 {
            let control = random_control(&mut random);
            let mut window = || {
                (
                    random.gen_bool(0.5),
                    NOW / 1_000 + random.gen_range(-3_600..=3_600),
                )
            };
            let windows = [window(), window()];
            let limits = random.gen_bool(0.8).then(|| reading(windows));
            let hold = hold_after_expiry(rate_limit_scope(&control.reason), limits.as_ref(), NOW);
            let (state, reason, until) = match &hold {
                Some((reason, until)) => (AccountState::RateLimited, reason.as_str(), Some(*until)),
                None => (AccountState::Ok, "rate_limit_ended", None),
            };
            let new = after_expiry(&control, limits.as_ref(), NOW);
            assert_eq!(
                new,
                (state, reason.to_owned(), until),
                "{control:?} {limits:?}"
            );
            if hold.is_some() {
                extended += 1;
            } else {
                ended += 1;
            }
            // Used-up windows that reset in the past say as much as no reading.
            let old = reading(windows.map(|(used, at)| (used, at.min(NOW / 1_000))));
            assert_eq!(
                after_expiry(&control, Some(&old), NOW),
                after_expiry(&control, None, NOW)
            );
        }
        assert!(extended > 10_000 && ended > 10_000);
    }
}
