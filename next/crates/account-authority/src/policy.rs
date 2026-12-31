//! What an account needs. Every value is given; a missing one is an error.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Where an attempt would run and how it would leave.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub machine: String,
    pub exit: String,
    pub network: String,
}

/// What ends a hold, the strictest last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lift {
    Time,
    /// A newer sign-in on the same Machine.
    Login,
    Person,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignalRule {
    /// The hold it makes.
    pub reason: String,
    pub lift: Lift,
    /// A hold that ends by time lasts at least this long.
    pub least_ms: u64,
    /// How long, if the signal does not tell.
    pub untold_ms: u64,
    /// It closes only the group that the signal names. Without a name it
    /// closes the account.
    pub by_group: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub sessions_at_once: u32,
    pub turns_at_once: u32,
    pub starts_per_hour: u32,
    /// Idle sessions beyond this are forgotten, never their attempts.
    pub sessions_kept: u32,
}

/// Points for what no person sends. Each costs one, and one comes back after
/// each `back_ms`. Once all are used a person has to give them back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Points {
    pub full: u32,
    pub back_ms: u64,
}

/// For what no person sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alone {
    pub session: Points,
    pub account: Points,
    /// Between two of them while the account recovers.
    pub recovery_gap_ms: u64,
    /// Between two that nobody asked for, at any time.
    pub unasked_gap_ms: u64,
    /// So many in a row that nobody asked for, then a person has to send one.
    pub unasked_in_row: u32,
    /// How often a failed session starts again without a person.
    pub restarts: u32,
}

/// Questions beside a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aside {
    pub gap_ms: u64,
    pub after_failure_ms: u64,
    /// None if zero.
    pub per_hour: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    /// Between two starts, and between first turns while the account recovers.
    pub start_gap_ms: u64,
    /// From the opening of the account to its first start.
    pub first_start_ms: u64,
    /// The account has recovered once nobody waited for this long.
    pub recovered_ms: u64,
    /// This many unplanned openings within the window are a crash loop. It
    /// ends when one opening has lasted for the window.
    pub brake_crashes: u32,
    pub brake_window_ms: u64,
    /// A person may start each session once in a crash loop.
    pub brake_lets_person: bool,
    pub limits: Limits,
    pub alone: Alone,
    pub aside: Aside,
    /// Something outside has to admit the account. Not known means no.
    pub admission_needed: bool,
    /// The last writer on the Machine has to ask once more. Nobody can yet, so
    /// such an account stays closed.
    pub confirm_needed: bool,
    /// The only places. None listed means nowhere.
    pub places: BTreeSet<Place>,
    /// Each rule of a signal makes a hold of its own.
    pub signals: BTreeMap<String, Vec<SignalRule>>,
    /// A signal that is not listed holds the account until a person looks.
    pub unlisted_signal_holds: bool,
    /// A longer time that the Provider tells is not believed.
    pub longest_hold_ms: u64,
    /// The account may be used with a sign-in of its own, without a handover.
    pub own_login_allowed: bool,
    /// How long an admitted attempt may wait for its first byte.
    pub lease_ms: u64,
    /// From the first to the last byte.
    pub write_ms: u64,
    /// How long a change waits for a write that has begun, before it cuts it.
    pub cut_ms: u64,
}

/// What a plugin or a setting asks for. It is only ever added.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Extra {
    pub start_gap_ms: Option<u64>,
    pub first_start_ms: Option<u64>,
    pub recovered_ms: Option<u64>,
    pub brake_crashes: Option<u32>,
    pub brake_window_ms: Option<u64>,
    pub limits: Option<Limits>,
    pub alone: Option<Alone>,
    pub aside: Option<Aside>,
    pub admission_needed: bool,
    pub confirm_needed: bool,
    pub unlisted_signal_holds: bool,
    pub places: Option<BTreeSet<Place>>,
    pub signals: BTreeMap<String, SignalRule>,
}

const HOUR_MS: u64 = 60 * 60 * 1000;
/// No wait is longer. It keeps sums and stored times small.
pub(crate) const LONGEST_MS: u64 = 366 * 24 * HOUR_MS;

impl SignalRule {
    pub(crate) fn unlisted() -> Self {
        Self {
            reason: "unlisted_signal".into(),
            lift: Lift::Person,
            least_ms: 0,
            untold_ms: 0,
            by_group: false,
        }
    }
}

impl Points {
    fn stricter(self, other: Self) -> Self {
        Self {
            full: self.full.min(other.full),
            back_ms: self.back_ms.max(other.back_ms),
        }
    }
}

impl Alone {
    fn stricter(self, other: Self) -> Self {
        Self {
            session: self.session.stricter(other.session),
            account: self.account.stricter(other.account),
            recovery_gap_ms: self.recovery_gap_ms.max(other.recovery_gap_ms),
            unasked_gap_ms: self.unasked_gap_ms.max(other.unasked_gap_ms),
            unasked_in_row: self.unasked_in_row.min(other.unasked_in_row),
            restarts: self.restarts.min(other.restarts),
        }
    }
}

impl Policy {
    /// The policy with what `extra` adds. For each value the stricter one of
    /// the two counts, so nothing that this policy refuses gets through.
    #[must_use]
    pub fn with(&self, extra: &Extra) -> Self {
        let mut all = self.clone();
        let longer = |mine: &mut u64, other: Option<u64>| {
            *mine = (*mine).max(other.unwrap_or(0));
        };
        longer(&mut all.start_gap_ms, extra.start_gap_ms);
        longer(&mut all.first_start_ms, extra.first_start_ms);
        longer(&mut all.recovered_ms, extra.recovered_ms);
        longer(&mut all.brake_window_ms, extra.brake_window_ms);
        if let Some(crashes) = extra.brake_crashes {
            all.brake_crashes = all.brake_crashes.min(crashes);
        }
        if let Some(limits) = extra.limits {
            let mine = &mut all.limits;
            mine.sessions_at_once = mine.sessions_at_once.min(limits.sessions_at_once);
            mine.turns_at_once = mine.turns_at_once.min(limits.turns_at_once);
            mine.starts_per_hour = mine.starts_per_hour.min(limits.starts_per_hour);
            mine.sessions_kept = mine.sessions_kept.min(limits.sessions_kept);
        }
        if let Some(alone) = extra.alone {
            all.alone = all.alone.stricter(alone);
        }
        if let Some(aside) = extra.aside {
            all.aside = Aside {
                gap_ms: all.aside.gap_ms.max(aside.gap_ms),
                after_failure_ms: all.aside.after_failure_ms.max(aside.after_failure_ms),
                per_hour: all.aside.per_hour.min(aside.per_hour),
            };
        }
        all.admission_needed |= extra.admission_needed;
        all.confirm_needed |= extra.confirm_needed;
        all.unlisted_signal_holds |= extra.unlisted_signal_holds;
        if let Some(places) = &extra.places {
            all.places.retain(|place| places.contains(place));
        }
        for (name, rule) in &extra.signals {
            // The hold that there would be without this rule stays as well.
            let rules = all.signals.entry(name.clone()).or_insert_with(|| {
                let unlisted = self.unlisted_signal_holds;
                unlisted.then(SignalRule::unlisted).into_iter().collect()
            });
            if !rules.contains(rule) {
                rules.push(rule.clone());
            }
        }
        all
    }

    /// The first value that makes no sense, by name.
    ///
    /// # Errors
    /// The policy cannot be used.
    pub fn check(&self) -> Result<(), &'static str> {
        let times = [
            ("start_gap_ms", self.start_gap_ms),
            ("first_start_ms", self.first_start_ms),
            ("recovered_ms", self.recovered_ms),
            ("brake_window_ms", self.brake_window_ms),
            ("alone.session.back_ms", self.alone.session.back_ms),
            ("alone.account.back_ms", self.alone.account.back_ms),
            ("alone.recovery_gap_ms", self.alone.recovery_gap_ms),
            ("alone.unasked_gap_ms", self.alone.unasked_gap_ms),
            ("aside.gap_ms", self.aside.gap_ms),
            ("aside.after_failure_ms", self.aside.after_failure_ms),
            ("longest_hold_ms", self.longest_hold_ms),
            ("lease_ms", self.lease_ms),
            ("write_ms", self.write_ms),
            ("cut_ms", self.cut_ms),
        ];
        for (name, ms) in times {
            if ms == 0 || ms > LONGEST_MS {
                return Err(name);
            }
        }
        if self.brake_crashes == 0 || self.brake_crashes > 16 {
            return Err("brake_crashes");
        }
        let counts = [
            ("sessions_at_once", self.limits.sessions_at_once, 1_000),
            ("turns_at_once", self.limits.turns_at_once, 1_000),
            ("starts_per_hour", self.limits.starts_per_hour, 1_000),
            ("sessions_kept", self.limits.sessions_kept, 10_000),
            ("alone.session.full", self.alone.session.full, 1_000),
            ("alone.account.full", self.alone.account.full, 1_000),
            ("alone.unasked_in_row", self.alone.unasked_in_row, 1_000),
            ("alone.restarts", self.alone.restarts, 10),
            ("aside.per_hour", self.aside.per_hour, 1_000),
        ];
        for (name, count, most) in counts {
            if count > most {
                return Err(name);
            }
        }
        if self.places.len() > 64 {
            return Err("places");
        }
        if self.signals.len() > 256
            || self
                .signals
                .values()
                .any(|rules| rules.is_empty() || rules.len() > 16)
            || self.signals.values().flatten().any(|rule| {
                rule.reason.is_empty()
                    || rule.reason.len() > 256
                    || rule.least_ms > LONGEST_MS
                    || rule.untold_ms > LONGEST_MS
                    || rule.untold_ms < rule.least_ms
            })
        {
            return Err("signals");
        }
        Ok(())
    }
}
