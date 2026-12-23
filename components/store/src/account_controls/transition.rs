//! What a change does to an account's stored control. The Store reads the
//! record, asks here, and writes the answer in the same transaction.

use super::{AccountState, claude_hold, merge_rate_limit};

/// The most characters of a stored reason.
const REASON_LIMIT: usize = 256;

/// The stored record a change is decided on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub state: AccountState,
    pub reason: String,
    pub until_ms: Option<i64>,
    pub revision: i64,
}

impl Stored {
    /// An account without a record.
    pub const NONE: Self = Self {
        state: AccountState::Ok,
        reason: String::new(),
        until_ms: None,
        revision: 0,
    };
}

/// A requested state, with its reason and end.
pub type Requested<'a> = (AccountState, &'a str, Option<i64>);

/// Replace the state over exactly the `expected` revision, or over any.
/// `None` when another one is stored.
#[must_use]
pub fn replace(
    revision: i64,
    expected: Option<i64>,
    (state, reason, until_ms): Requested<'_>,
) -> Option<Stored> {
    expected
        .is_none_or(|expected| expected == revision)
        .then(|| Stored {
            state,
            reason: bounded(reason, REASON_LIMIT),
            until_ms,
            revision: revision.saturating_add(1),
        })
}

/// Raise the account to the state a backend signal asks for. It never lowers
/// a more severe state and never replaces an owner's block. `None` when
/// nothing is written. `stop_units` writes also when the state stays.
#[must_use]
pub fn raise(
    stored: Stored,
    (next, reason, until_ms): Requested<'_>,
    stop_units: bool,
    now_ms: i64,
) -> Option<Stored> {
    let raised = stored.state != AccountState::Blocked
        && next.severity() >= stored.state.severity()
        && !claude_hold::keeps((stored.state, &stored.reason), (next, reason));
    if !raised && !stop_units {
        return None;
    }
    let revision = stored.revision.saturating_add(1);
    if !raised {
        return Some(Stored { revision, ..stored });
    }
    let limited = AccountState::RateLimited;
    let (reason, until_ms) = if stored.state == limited && next == limited {
        // A second rate limit while one runs: another quota group's refusal
        // widens it to the whole account.
        let (reason, until_ms) = merge_rate_limit(
            (&stored.reason, stored.until_ms),
            (reason, until_ms),
            now_ms,
        );
        (bounded(&reason, REASON_LIMIT), until_ms)
    } else {
        (bounded(reason, REASON_LIMIT), until_ms)
    };
    Some(Stored {
        state: next,
        reason,
        until_ms,
        revision,
    })
}

/// At most `limit` characters of `text`, without control characters.
#[must_use]
pub fn bounded(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};

    /// The decision as it stood inside the SQL code, copied unchanged. The
    /// last part is the revision.
    fn raise_in_sql(
        (current_state, current_reason, current_until, revision): (
            AccountState,
            String,
            Option<i64>,
            i64,
        ),
        (next, reason, until): Requested<'_>,
        stop_units: bool,
        now_ms: i64,
    ) -> Option<(AccountState, String, Option<i64>, i64)> {
        let raised = current_state != AccountState::Blocked
            && next.severity() >= current_state.severity()
            && !claude_hold::keeps((current_state, &current_reason), (next, reason));
        if !raised && !stop_units {
            return None;
        }
        let (state, reason, until) = if raised
            && current_state == AccountState::RateLimited
            && next == AccountState::RateLimited
        {
            let (reason, until) =
                merge_rate_limit((&current_reason, current_until), (reason, until), now_ms);
            (next, bounded(&reason, 256), until)
        } else if raised {
            (next, bounded(reason, 256), until)
        } else {
            (current_state, current_reason, current_until)
        };
        Some((state, reason, until, revision.saturating_add(1)))
    }

    #[test]
    fn a_raise_decides_as_the_sql_code_did() {
        let mut random = StdRng::seed_from_u64(1);
        let long = "\u{e9}\u{1}".repeat(300);
        let reasons = [
            "login_rejected:3:hawk",
            "login_rejected:4:hawk",
            "login_rejected:4:falcon",
            "login_rejected:x:hawk",
            "unknown_login_rejected",
            "account_on_hold",
            "rate_limited",
            "rate_limited:gemini",
            "rate_limited:claude_gpt",
            "rate_limited:other",
            "signed_in_again",
            "",
            &long,
        ];
        let now_ms = 1_000;
        let (mut written, mut kept) = (0, 0);
        for _ in 0..200_000 {
            let mut record = || {
                (
                    *AccountState::ALL.choose(&mut random).unwrap(),
                    *reasons.choose(&mut random).unwrap(),
                    random
                        .gen_bool(0.7)
                        .then(|| now_ms + random.gen_range(-2..=2)),
                )
            };
            let (current, next) = (record(), record());
            let stop_units = random.gen_bool(0.3);
            let revision = *[0, 7, i64::MAX].choose(&mut random).unwrap();
            let old = raise_in_sql(
                (current.0, current.1.to_owned(), current.2, revision),
                next,
                stop_units,
                now_ms,
            );
            let stored = Stored {
                state: current.0,
                reason: current.1.to_owned(),
                until_ms: current.2,
                revision,
            };
            let new = raise(stored, next, stop_units, now_ms);
            let new = new.map(|new| (new.state, new.reason, new.until_ms, new.revision));
            assert_eq!(new, old, "{current:?} {next:?} {stop_units}");
            if old.is_some() {
                written += 1;
            } else {
                kept += 1;
            }
        }
        assert!(written > 10_000 && kept > 10_000);
    }

    #[test]
    fn a_replacement_needs_the_expected_revision() {
        let next = (AccountState::Blocked, "owner\n", Some(5));
        let written = Stored {
            state: AccountState::Blocked,
            reason: "owner".into(),
            until_ms: Some(5),
            revision: 4,
        };
        assert_eq!(replace(3, Some(3), next), Some(written.clone()));
        assert_eq!(replace(3, None, next), Some(written));
        assert_eq!(replace(3, Some(2), next), None);
        assert_eq!(replace(3, Some(0), next), None);
    }
}
