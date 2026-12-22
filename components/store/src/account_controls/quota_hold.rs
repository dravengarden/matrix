//! Independent quota holds, evaluated in shadow of [`super::gate`].
//!
//! `contracts/actor-sdk-v1/provider-packs/quota-hold.ts` replaces the rule
//! that widens a second quota group's refusal to the whole account
//! (req-a8k4mg). This is the same policy over the Controller's own signals,
//! held to the Pack by `quota-hold-vectors.json`. It decides nothing: the
//! Controller only reports where it would have differed.

use super::{
    AccountState, CLAUDE_GPT_GROUP, Control, DEFAULT_RATE_LIMIT_MS, GEMINI_GROUP, Gate,
    MAX_QUOTA_RESET_MS, group_reset_ms, rate_limit_scope,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The holds of one account. An expired deadline stays until a probe settles
/// it, so an ended hold can still be told apart from none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuotaHolds {
    pub groups: BTreeMap<String, i64>,
    pub account_wide: Option<i64>,
}

impl QuotaHolds {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty() && self.account_wide.is_none()
    }

    /// Record a refusal of `group` (`None`: account-wide). The later end wins.
    pub fn record(&mut self, group: Option<&str>, now_ms: i64, reset_ms: Option<i64>) {
        let until = reset_ms
            .filter(|reset| *reset > now_ms && *reset - now_ms <= MAX_QUOTA_RESET_MS)
            .unwrap_or_else(|| now_ms.saturating_add(DEFAULT_RATE_LIMIT_MS));
        let hold = match group {
            Some(group) => self.groups.entry(group.to_owned()).or_insert(until),
            None => self.account_wide.get_or_insert(until),
        };
        *hold = until.max(*hold);
    }

    /// When a dispatch of `group` may run; `None` when it may run now. An
    /// unknown group waits for every hold.
    #[must_use]
    pub fn held_until(&self, group: Option<&str>, now_ms: i64) -> Option<i64> {
        let running = |until: &i64| *until > now_ms;
        self.account_wide.filter(running).or_else(|| {
            match group {
                Some(group) => self.groups.get(group).copied(),
                None => self.groups.values().copied().max(),
            }
            .filter(running)
        })
    }

    /// Whether an ended hold that applies to `group` still awaits its probe,
    /// which may extend it. Admission by such a hold is not yet a decision.
    #[must_use]
    pub fn probe_due(&self, group: Option<&str>, now_ms: i64) -> bool {
        let ended = |until: &i64| *until <= now_ms;
        self.account_wide.as_ref().is_some_and(ended)
            || match group {
                Some(group) => self.groups.get(group).is_some_and(ended),
                None => self.groups.values().any(ended),
            }
    }

    /// Settle the first dispatch after a hold of `group` ended. A concurrent
    /// refusal that renewed the hold outlives a stale recovery.
    pub fn settle(&mut self, group: Option<&str>, now_ms: i64, exhausted: Option<Option<i64>>) {
        if let Some(reset) = exhausted {
            self.record(group, now_ms, reset);
            return;
        }
        match group {
            Some(group) => {
                if self.groups.get(group).is_some_and(|until| *until <= now_ms) {
                    self.groups.remove(group);
                }
            }
            None => self.account_wide = self.account_wide.filter(|until| *until > now_ms),
        }
    }

    /// Settle every ended hold against one usage observation. An ended
    /// account-wide hold leaves a separate hold per group still used up.
    pub fn settle_with_usage(&mut self, rate_limits: Option<&serde_json::Value>, now_ms: i64) {
        let reset = |group: &str| group_reset_ms(rate_limits?, group, now_ms);
        let mut ended: BTreeSet<String> = self
            .groups
            .iter()
            .filter(|(_, until)| **until <= now_ms)
            .map(|(group, _)| group.clone())
            .collect();
        if self.account_wide.is_some_and(|until| until <= now_ms) {
            self.settle(None, now_ms, None);
            ended.extend(
                [GEMINI_GROUP, CLAUDE_GPT_GROUP]
                    .into_iter()
                    .filter(|group| reset(group).is_some())
                    .map(str::to_owned),
            );
        }
        for group in ended {
            self.settle(Some(&group), now_ms, reset(&group).map(Some));
        }
    }
}

/// How the shadow decision of one dispatch relates to the enforced one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Agree,
    /// Enforcement parks a prompt independent holds would run.
    ShadowAdmits,
    /// Enforcement runs a prompt independent holds would park.
    ShadowHolds,
}

impl Outcome {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agree => "agree",
            Self::ShadowAdmits => "shadow_admits",
            Self::ShadowHolds => "shadow_holds",
        }
    }
}

/// One comparison worth reporting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub outcome: Outcome,
    pub held_until_ms: Option<i64>,
    pub probe_due: bool,
}

type Reported = (String, Option<String>, Outcome, bool);

#[derive(Debug)]
struct Entry {
    holds: QuotaHolds,
    revision: i64,
    reported: BTreeSet<Reported>,
}

/// The shadow holds of every observed account, in memory only.
#[derive(Debug, Default)]
pub struct Shadow(HashMap<String, Entry>);

impl Shadow {
    /// Start observing `account` from its durable control. An account-wide
    /// limit does not say which groups it was widened from, so an account
    /// found in one stays unobserved until that limit is gone.
    pub fn observe(&mut self, account: &str, control: Option<&Control>) {
        if self.0.contains_key(account) {
            return;
        }
        let mut holds = QuotaHolds::default();
        if let Some(control) = control.filter(|c| c.state == AccountState::RateLimited) {
            let (Some(group), Some(until)) = (rate_limit_scope(&control.reason), control.until_ms)
            else {
                return;
            };
            holds.groups.insert(group.to_owned(), until);
        }
        self.0.insert(
            account.to_owned(),
            Entry {
                holds,
                revision: control.map_or(0, |c| c.revision),
                reported: BTreeSet::new(),
            },
        );
    }

    #[must_use]
    pub fn holds(&self, account: &str) -> Option<&QuotaHolds> {
        self.0.get(account).map(|entry| &entry.holds)
    }

    pub fn record(
        &mut self,
        account: &str,
        group: Option<&str>,
        now_ms: i64,
        reset_ms: Option<i64>,
    ) {
        if let Some(entry) = self.0.get_mut(account) {
            entry.holds.record(group, now_ms, reset_ms);
        }
    }

    pub fn settle(&mut self, account: &str, limits: Option<&serde_json::Value>, now_ms: i64) {
        if let Some(entry) = self.0.get_mut(account) {
            entry.holds.settle_with_usage(limits, now_ms);
        }
    }

    /// The owner returned the account to `ok`: nothing is held any more.
    pub fn reset(&mut self, account: &str) {
        self.0.remove(account);
    }

    /// Compare the enforced decision of an admitted account's dispatch.
    /// `None` when no quota limit is involved, another state decides, the
    /// account is unobserved, or this control revision already reported it:
    /// a parked session asks again on every scan.
    pub fn compare(
        &mut self,
        account: &str,
        session: &str,
        control: Option<&Control>,
        group: Option<&str>,
        enforced: &Gate,
        now_ms: i64,
    ) -> Option<Comparison> {
        let limited = match control.map_or(AccountState::Ok, |c| c.state) {
            AccountState::Ok => false,
            AccountState::RateLimited => true,
            _ => return None,
        };
        self.observe(account, control);
        let entry = self.0.get_mut(account)?;
        if !limited && entry.holds.is_empty() {
            return None;
        }
        let held_until_ms = entry.holds.held_until(group, now_ms);
        let probe_due = entry.holds.probe_due(group, now_ms);
        let outcome = match (enforced, held_until_ms) {
            (Gate::Park(_), None) => Outcome::ShadowAdmits,
            (Gate::Proceed { .. }, Some(_)) => Outcome::ShadowHolds,
            _ => Outcome::Agree,
        };
        let revision = control.map_or(0, |c| c.revision);
        if entry.revision != revision {
            entry.revision = revision;
            entry.reported.clear();
        }
        entry
            .reported
            .insert((
                session.to_owned(),
                group.map(str::to_owned),
                outcome,
                probe_due,
            ))
            .then_some(Comparison {
                outcome,
                held_until_ms,
                probe_due,
            })
    }
}

#[cfg(test)]
#[path = "quota_hold_tests.rs"]
mod tests;
