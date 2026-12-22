//! Independent quota holds: one end per refused quota group (req-a8k4mg).
//!
//! The durable [`Control`] has room for one limit, so a second group's
//! refusal widens it to the whole account. While an account's holds are known
//! they decide its dispatches ([`gate`]) and the widened record is only the
//! fallback of a Controller that does not know them. The same policy runs in
//! `contracts/actor-sdk-v1/provider-packs/quota-hold.ts`; both are held to
//! `quota-hold-vectors.json`.

use super::{
    AccountState, CLAUDE_GPT_GROUP, Control, DEFAULT_RATE_LIMIT_MS, GEMINI_GROUP, Gate, GateInput,
    MAX_QUOTA_RESET_MS, group_reset_ms, merge_rate_limit, rate_limit_reason, rate_limit_scope,
    rate_limit_wait,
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

    /// The hold a dispatch of `group` waits for, as its scope (`None`:
    /// account-wide) and end; `None` when it may run now. An unknown group
    /// waits for every hold.
    #[must_use]
    pub fn held_by(&self, group: Option<&str>, now_ms: i64) -> Option<(Option<&str>, i64)> {
        let running = |(_, until): &(Option<&str>, i64)| *until > now_ms;
        let groups = self
            .groups
            .iter()
            .map(|(name, until)| (Some(&**name), *until));
        self.account_wide
            .map(|until| (None, until))
            .filter(running)
            .or_else(|| {
                groups
                    .filter(|(name, _)| group.is_none() || *name == group)
                    .filter(running)
                    .max_by_key(|(_, until)| *until)
            })
    }

    /// When a dispatch of `group` may run; `None` when it may run now.
    #[must_use]
    pub fn held_until(&self, group: Option<&str>, now_ms: i64) -> Option<i64> {
        self.held_by(group, now_ms).map(|(_, until)| until)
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

    /// Settle the ended holds a dispatch of `group` depends on against one
    /// usage observation; another group's ended hold keeps waiting for a
    /// dispatch of its own. An ended account-wide hold leaves a separate hold
    /// per group still used up. Returns what it settled, in order.
    pub fn settle_with_usage(
        &mut self,
        group: Option<&str>,
        rate_limits: Option<&serde_json::Value>,
        now_ms: i64,
    ) -> Vec<Settlement> {
        let mut settled = Vec::new();
        let reset = |group: &str| group_reset_ms(rate_limits?, group, now_ms);
        let mut ended: BTreeSet<String> = self
            .groups
            .iter()
            .filter(|(name, until)| {
                **until <= now_ms && group.is_none_or(|group| group == name.as_str())
            })
            .map(|(group, _)| group.clone())
            .collect();
        if self.account_wide.is_some_and(|until| until <= now_ms) {
            settled.push(Settlement::default());
            ended.extend(
                [GEMINI_GROUP, CLAUDE_GPT_GROUP]
                    .into_iter()
                    .filter(|group| reset(group).is_some())
                    .map(str::to_owned),
            );
        }
        settled.extend(ended.into_iter().map(|group| Settlement {
            reset_ms: reset(&group),
            group: Some(group),
        }));
        for Settlement { group, reset_ms } in &settled {
            self.settle(group.as_deref(), now_ms, reset_ms.map(Some));
        }
        settled
    }
}

/// One ended hold (`None`: account-wide) and the reset that extends it, or
/// `None` when its quota is back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settlement {
    pub group: Option<String>,
    pub reset_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Refused {
        group: Option<String>,
        reset_ms: Option<i64>,
    },
    Settled(Vec<Settlement>),
    Cleared,
}

/// One change of an observed account's holds, for the Provider Pack to repeat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub account: String,
    pub before: QuotaHolds,
    pub event: Event,
    pub after: QuotaHolds,
    pub now_ms: i64,
    /// The control revision `after` accounts for.
    pub revision: i64,
}

/// The dispatch gate of one prompt of an account whose holds are known. They
/// decide only what the durable limit would: admission and every other
/// account state come first, as in [`super::gate`].
#[must_use]
pub fn gate(input: &GateInput<'_>, holds: &QuotaHolds) -> Gate {
    if !input.admitted || !quota_decides(input.control) {
        return super::gate(input);
    }
    if let Some((scope, until)) = holds.held_by(input.quota_group, input.now_ms) {
        return Gate::Park(rate_limit_wait(scope, until));
    }
    Gate::Proceed {
        clears_rate_limit: holds.probe_due(input.quota_group, input.now_ms)
            || input
                .control
                .is_some_and(|control| control.rate_limit_ended(input.now_ms)),
    }
}

/// [`super::revival_allowed`] of an account whose holds are known: only an
/// account-wide hold keeps a worker from starting.
pub fn revival_allowed(
    admitted: bool,
    control: Option<&Control>,
    holds: &QuotaHolds,
    now_ms: i64,
) -> Result<(), String> {
    let input = GateInput {
        admitted,
        control,
        quota_group: None,
        now_ms,
    };
    let account_wide = QuotaHolds {
        groups: BTreeMap::new(),
        account_wide: holds.account_wide,
    };
    match gate(&input, &account_wide) {
        Gate::Proceed { .. } => Ok(()),
        Gate::Park(reason) => Err(reason),
    }
}

/// Whether the account is in a state quota limits decide in.
fn quota_decides(control: Option<&Control>) -> bool {
    control
        .is_none_or(|control| matches!(control.state, AccountState::Ok | AccountState::RateLimited))
}

/// The holds a durable record names by itself. An account-wide limit does not
/// say which groups it was widened from, so it names none.
fn named_by(control: Option<&Control>) -> Option<QuotaHolds> {
    let mut holds = QuotaHolds::default();
    if let Some(control) = control.filter(|c| c.state == AccountState::RateLimited) {
        let group = rate_limit_scope(&control.reason)?;
        holds.groups.insert(group.to_owned(), control.until_ms?);
    }
    Some(holds)
}

/// The limit to write so that a Controller which only has the durable record
/// also waits for the extensions in `settled`; `None` when a running limit
/// already covers their groups. It then widens like another refusal would.
#[must_use]
pub fn uncovered(
    control: &Control,
    settled: &[Settlement],
    now_ms: i64,
) -> Option<(String, Option<i64>)> {
    let mut limit = (control.state == AccountState::RateLimited
        && !control.rate_limit_ended(now_ms))
    .then(|| (control.reason.clone(), control.until_ms));
    let mut widened = false;
    for Settlement { group, reset_ms } in settled.iter().filter(|s| s.reset_ms.is_some()) {
        let next = rate_limit_reason(group.as_deref());
        limit = Some(match limit {
            Some((reason, until)) if rate_limit_scope(&reason).is_none() || reason == next => {
                (reason, until)
            }
            Some((reason, until)) => {
                widened = true;
                merge_rate_limit((&reason, until), (&next, *reset_ms), now_ms)
            }
            None => {
                widened = true;
                (next, *reset_ms)
            }
        });
    }
    limit.filter(|_| widened)
}

/// How the holds' decision of one dispatch relates to the durable limit's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Agree,
    /// The limit parks a prompt independent holds run.
    HoldsAdmit,
    /// The limit runs a prompt independent holds park.
    HoldsPark,
}

impl Outcome {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agree => "agree",
            Self::HoldsAdmit => "holds_admit",
            Self::HoldsPark => "holds_park",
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
    /// The control revision the holds account for.
    recorded: i64,
    /// The revision the last reported change carried.
    sent: i64,
    /// Read from the durable record and unchanged since.
    named: bool,
    /// A write of the account's record is in progress: a newer revision may
    /// be visible before the holds account for it.
    writing: bool,
    /// The control revision `reported` belongs to.
    compared: i64,
    reported: BTreeSet<Reported>,
}

/// The holds of every account that has them known, in memory only.
#[derive(Debug, Default)]
pub struct KnownHolds {
    accounts: HashMap<String, Entry>,
}

impl KnownHolds {
    /// The holds that decide for `account` under its durable record, or
    /// `None` when that record must decide. Holds count only for the revision
    /// they account for: a record that moved on without them is read afresh.
    pub fn current(&mut self, account: &str, control: Option<&Control>) -> Option<&QuotaHolds> {
        if !quota_decides(control) {
            return None;
        }
        let revision = control.map_or(0, |c| c.revision);
        if self
            .accounts
            .get(account)
            .is_some_and(|entry| entry.recorded < revision && !entry.writing)
        {
            self.accounts.remove(account);
        }
        if !self.accounts.contains_key(account) {
            self.insert(account, named_by(control)?, revision, true);
        }
        self.holds(account)
    }

    /// Take over the holds an account's actor kept. They must account for
    /// exactly this control revision: an actor that missed a refusal has
    /// another one. They never replace holds this process already changed.
    pub fn restore(
        &mut self,
        account: &str,
        control: &Control,
        holds: QuotaHolds,
        revision: i64,
    ) -> bool {
        let unchanged = self
            .accounts
            .get(account)
            .is_none_or(|entry| entry.named && entry.recorded == revision && !entry.writing);
        let explained = unchanged
            && quota_decides(Some(control))
            && control.revision == revision
            && !holds.is_empty();
        if explained {
            self.insert(account, holds, revision, false);
        }
        explained
    }

    fn insert(&mut self, account: &str, holds: QuotaHolds, revision: i64, named: bool) {
        self.accounts.insert(
            account.to_owned(),
            Entry {
                holds,
                recorded: revision,
                sent: revision,
                named,
                writing: false,
                compared: revision,
                reported: BTreeSet::new(),
            },
        );
    }

    #[must_use]
    pub fn holds(&self, account: &str) -> Option<&QuotaHolds> {
        self.accounts.get(account).map(|entry| &entry.holds)
    }

    /// Keep the holds of `account` deciding while its record is written.
    pub fn begin_write(&mut self, account: &str, control: Option<&Control>) {
        if self.current(account, control).is_some()
            && let Some(entry) = self.accounts.get_mut(account)
        {
            entry.writing = true;
        }
    }

    pub fn end_write(&mut self, account: &str) {
        if let Some(entry) = self.accounts.get_mut(account) {
            entry.writing = false;
        }
    }

    /// Forget holds that may have missed a write.
    pub fn forget(&mut self, account: &str) {
        self.accounts.remove(account);
    }

    /// The record moved from revision `from` to `to` by settling a limit,
    /// which changes no hold.
    pub fn advance(&mut self, account: &str, from: i64, to: i64) {
        if let Some(entry) = self.accounts.get_mut(account)
            && entry.recorded == from
        {
            entry.recorded = to;
        }
    }

    pub fn record(
        &mut self,
        account: &str,
        group: Option<&str>,
        now_ms: i64,
        reset_ms: Option<i64>,
        revision: i64,
    ) -> Option<Change> {
        let entry = self.accounts.get_mut(account)?;
        entry.recorded = entry.recorded.max(revision);
        entry.sent = entry.recorded;
        entry.named = false;
        let before = entry.holds.clone();
        entry.holds.record(group, now_ms, reset_ms);
        Some(Change {
            account: account.to_owned(),
            before,
            event: Event::Refused {
                group: group.map(str::to_owned),
                reset_ms,
            },
            after: entry.holds.clone(),
            now_ms,
            revision: entry.recorded,
        })
    }

    /// Settle the ended holds a dispatch of `group` depends on. Reported also
    /// when nothing was settled but the holds now account for another
    /// revision, so the actor's copy stays restorable.
    pub fn settle(
        &mut self,
        account: &str,
        group: Option<&str>,
        limits: Option<&serde_json::Value>,
        now_ms: i64,
    ) -> Option<Change> {
        let entry = self.accounts.get_mut(account)?;
        let before = entry.holds.clone();
        let settled = entry.holds.settle_with_usage(group, limits, now_ms);
        entry.named &= settled.is_empty();
        let moved = !before.is_empty() && entry.sent != entry.recorded;
        (moved || !settled.is_empty()).then(|| {
            entry.sent = entry.recorded;
            Change {
                account: account.to_owned(),
                before,
                event: Event::Settled(settled),
                after: entry.holds.clone(),
                now_ms,
                revision: entry.recorded,
            }
        })
    }

    /// The owner returned the account to `ok`: nothing is held any more.
    pub fn reset(&mut self, account: &str, now_ms: i64, revision: i64) -> Option<Change> {
        let before = self.accounts.remove(account)?.holds;
        (!before.is_empty()).then(|| Change {
            account: account.to_owned(),
            before,
            event: Event::Cleared,
            after: QuotaHolds::default(),
            now_ms,
            revision,
        })
    }

    /// Compare the durable limit's decision `limit` of an admitted account's
    /// dispatch with its holds'. `None` when no quota limit is involved, the
    /// holds are unknown, or this control revision already reported it: a
    /// parked session asks again on every scan.
    pub fn compare(
        &mut self,
        account: &str,
        session: &str,
        input: &GateInput<'_>,
        limit: &Gate,
    ) -> Option<Comparison> {
        let (group, now_ms) = (input.quota_group, input.now_ms);
        let limited = input
            .control
            .is_some_and(|control| control.state == AccountState::RateLimited);
        let entry = self
            .accounts
            .get_mut(account)
            .filter(|entry| limited || !entry.holds.is_empty())?;
        let held_until_ms = entry.holds.held_until(group, now_ms);
        let probe_due = entry.holds.probe_due(group, now_ms);
        let outcome = match (limit, held_until_ms) {
            (Gate::Park(_), None) => Outcome::HoldsAdmit,
            (Gate::Proceed { .. }, Some(_)) => Outcome::HoldsPark,
            _ => Outcome::Agree,
        };
        let revision = input.control.map_or(0, |c| c.revision);
        if entry.compared != revision {
            entry.compared = revision;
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
