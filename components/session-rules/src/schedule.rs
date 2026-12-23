//! When a timer may send its prompt.
//!
//! A session has at most one wakeup its agent asked for, and any number of
//! drafts its owner scheduled. After an outage many are overdue at once; those
//! of one Provider account leave one at a time, so the account sees no burst.

use serde::{Deserialize, Serialize};

use super::Now;

/// The bounds the agent's tool promises for a wakeup.
const MIN_DELAY_S: i64 = 60;
const MAX_DELAY_S: i64 = 3600;

/// Wakeups without a turn of the owner in between. A loop that arms itself
/// again must not use up the account; a legitimate one rarely runs this long.
pub const MAX_UNATTENDED: u32 = 100;

/// The gap between two overdue timers of one Provider account.
pub const OVERDUE_GAP_MS: i64 = 15_000;

/// How soon to look again while the session still waits for its Machine.
pub const RECONNECT_RECHECK_MS: i64 = 1_000;

/// When a wakeup asked for `delay_s` from now is due.
#[must_use]
pub fn wakeup_at(delay_s: i64, now: Now) -> i64 {
    now.unix_ms() + delay_s.clamp(MIN_DELAY_S, MAX_DELAY_S) * 1000
}

/// Whether a wakeup replaces the armed one. The latest generation wins,
/// whatever order the two arrive in.
#[must_use]
pub fn replaces(armed: Option<u64>, generation: u64) -> bool {
    armed.is_none_or(|armed| armed <= generation)
}

/// The number of this unattended wakeup after `earlier` ones, or `None` when
/// the limit is reached.
#[must_use]
pub fn unattended(earlier: u32) -> Option<u32> {
    let count = earlier.saturating_add(1);
    (count <= MAX_UNATTENDED).then_some(count)
}

/// Whether a timer of a session that is in the Trash, or leaves it now, was
/// missed. A missed one is never made up for: the owner put the session away,
/// so only a person decides whether its prompt still goes out.
#[must_use]
pub const fn missed(fire_at_ms: i64, now: Now) -> bool {
    fire_at_ms <= now.unix_ms()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    pub fire_at_ms: i64,
    /// When to look at it next: its time, or later while it waits its turn.
    pub not_before_ms: i64,
    /// Armed after its time had passed, so it may be one of many.
    pub overdue: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Due {
    Fire,
    Wait { until_ms: i64 },
}

impl Timer {
    #[must_use]
    pub const fn armed(fire_at_ms: i64, now: Now) -> Self {
        Self {
            fire_at_ms,
            not_before_ms: fire_at_ms,
            overdue: fire_at_ms <= now.unix_ms(),
        }
    }

    /// Whether a timer that is due fires. An overdue one waits until its
    /// session's Machine is back, since prompts queued before that would all
    /// leave at once, and until the last timer of its account is `gap_ms` away.
    #[must_use]
    pub fn due(self, now: Now, reconnecting: bool, account_fired: Option<i64>, gap_ms: i64) -> Due {
        let now = now.unix_ms();
        if !self.overdue {
            return Due::Fire;
        }
        if reconnecting {
            return Due::Wait {
                until_ms: now + RECONNECT_RECHECK_MS,
            };
        }
        match account_fired.map(|last| last + gap_ms) {
            Some(turn) if turn > now => Due::Wait { until_ms: turn },
            _ => Due::Fire,
        }
    }
}

/// A scheduled draft whose timer went off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    /// Its present schedule, if it still has one.
    pub fire_at_ms: Option<i64>,
    /// Open in an editor, being activated or being steered.
    pub in_use: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftDue {
    Send,
    /// Look again when it is no longer in use.
    Defer,
    /// The schedule was changed or removed since.
    Stale,
}

impl Draft {
    /// `expected` is the time the timer was armed for; without one any elapsed
    /// schedule counts.
    #[must_use]
    pub fn due(self, expected: Option<i64>, now: Now) -> DraftDue {
        let elapsed = self.fire_at_ms.is_some_and(|at| {
            at <= now.unix_ms() && expected.is_none_or(|expected| expected == at)
        });
        match (elapsed, self.in_use) {
            (false, _) => DraftDue::Stale,
            (true, true) => DraftDue::Defer,
            (true, false) => DraftDue::Send,
        }
    }

    /// What becomes of a deferred draft when an editor closes. One still in
    /// use stays deferred even if its schedule changed.
    #[must_use]
    pub fn released(self, now: Now) -> DraftDue {
        if self.in_use {
            DraftDue::Defer
        } else {
            self.due(None, now)
        }
    }
}
