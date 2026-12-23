//! The pace of native purges, one lane for each account on each Machine.
//!
//! What stops a purge holds for the whole account: a live writer, an offline
//! Machine, a check that times out. So one answer closes the lane and the
//! other rows of the account wait with it, instead of asking the same question
//! once for each row. Lanes are memory only. After a restart each account gets
//! one attempt, and only its success lets the next one follow.

use super::{SWEEP_INTERVAL, backoff_ms};
use crate::store::native_conversation_purges::{
    DEFERRED_RECHECK_MS, NativeConversationPurgeRecord,
};
use std::collections::HashMap;

/// Purges of one account in one sweep interval. The Machine refuses to start
/// a session of the account while it removes a conversation, so a backlog is
/// spread out instead of drained at once.
pub(super) const PER_INTERVAL: u32 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    /// The Machine was not asked. Says nothing about the account.
    Skipped,
    /// The Machine answered for this one conversation.
    Answered,
    /// The account or its Machine cannot purge now.
    Blocked,
    /// The Machine release does not look in every home of the account.
    Unproven,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct Key {
    machine: String,
    provider: String,
    account: String,
}

impl From<&NativeConversationPurgeRecord> for Key {
    fn from(record: &NativeConversationPurgeRecord) -> Self {
        Self {
            machine: record.machine_id.clone(),
            provider: record.provider_id.clone(),
            account: record.account_id.clone(),
        }
    }
}

#[derive(Default)]
struct Lane {
    answered: u32,
    blocked: i32,
    open_at_ms: i64,
}

#[derive(Default)]
pub(super) struct Lanes(HashMap<Key, Lane>);

impl Lanes {
    pub(super) fn open(&self, key: &Key, now_ms: i64) -> bool {
        self.0.get(key).is_none_or(|lane| lane.open_at_ms <= now_ms)
    }

    pub(super) fn record(&mut self, key: Key, step: Step, now_ms: i64) {
        if step == Step::Skipped {
            return;
        }
        let lane = self.0.entry(key).or_default();
        let wait_ms = match step {
            Step::Skipped => return,
            Step::Answered => {
                lane.blocked = 0;
                lane.answered += 1;
                if lane.answered < PER_INTERVAL {
                    return;
                }
                i64::try_from(SWEEP_INTERVAL.as_millis()).unwrap_or(i64::MAX)
            }
            Step::Blocked => {
                lane.blocked = lane.blocked.saturating_add(1);
                backoff_ms(lane.blocked)
            }
            Step::Unproven => DEFERRED_RECHECK_MS,
        };
        lane.answered = 0;
        lane.open_at_ms = now_ms.saturating_add(wait_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(account: &str) -> Key {
        Key {
            machine: "hawk".into(),
            provider: "antigravity".into(),
            account: account.into(),
        }
    }

    #[test]
    fn a_blocked_account_waits_longer_each_time_and_does_not_stop_another() {
        let mut lanes = Lanes::default();
        let mut now = 1_000;
        for wait in [30_000, 60_000, 120_000, 240_000, 480_000, 900_000, 900_000] {
            assert!(lanes.open(&key("a"), now));
            lanes.record(key("a"), Step::Blocked, now);
            assert!(!lanes.open(&key("a"), now + wait - 1));
            assert!(lanes.open(&key("b"), now));
            now += wait;
        }
        // One answer proves the account usable again.
        lanes.record(key("a"), Step::Answered, now);
        assert!(lanes.open(&key("a"), now));
        lanes.record(key("a"), Step::Blocked, now);
        assert!(lanes.open(&key("a"), now + 30_000));
    }

    #[test]
    fn a_backlog_is_paced_and_a_skipped_row_costs_nothing() {
        let mut lanes = Lanes::default();
        for _ in 0..100 {
            lanes.record(key("a"), Step::Skipped, 0);
        }
        for _ in 0..PER_INTERVAL {
            assert!(lanes.open(&key("a"), 0));
            lanes.record(key("a"), Step::Answered, 0);
        }
        assert!(!lanes.open(&key("a"), 59_999));
        assert!(lanes.open(&key("a"), 60_000));
        lanes.record(key("a"), Step::Unproven, 60_000);
        assert!(!lanes.open(&key("a"), 60_000 + DEFERRED_RECHECK_MS - 1));
    }
}
