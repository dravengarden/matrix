//! One pace for the timers of the Hub and of the session actors (Stage 7 of
//! `chg-n24pzc-hub-sunset`): after an outage those of one Provider account
//! leave one at a time, whoever has the session.
use super::*;
use crate::matrix_session_rules::{
    Now,
    schedule::{Due, OVERDUE_GAP_MS, RECONNECT_RECHECK_MS, Timer},
};

/// The longest time between two looks at a session whose Machine is away.
/// Each look is a commit of the actor.
const LOOK_AGAIN_MS: i64 = 60_000;

fn look_again(at_ms: i64, now_ms: i64) -> i64 {
    let wait = (now_ms - at_ms) / 10;
    now_ms + wait.clamp(RECONNECT_RECHECK_MS, LOOK_AGAIN_MS)
}

impl Hub {
    /// When to look again at a timer that sends nothing, while nobody knows
    /// whether the session's worker is there.
    #[must_use]
    pub fn actor_awaits_machine(&self, session_id: &str, at_ms: i64, now_ms: i64) -> Option<i64> {
        self.session_runtime_reconciliation_pending(session_id)
            .then(|| look_again(at_ms, now_ms))
    }

    /// When a timer last fired for this account, of the Hub or of an actor.
    #[must_use]
    pub fn timer_fired_at(&self, account: &(String, String)) -> Option<i64> {
        let actors = self.inner.actor_sessions.lock();
        actors.timers.get(account).copied()
    }

    pub fn timer_fired(&self, account: (String, String), at_ms: i64) {
        let mut actors = self.inner.actor_sessions.lock();
        actors.timers.insert(account, at_ms);
    }

    /// Whether a timer of an actor that was due at `at_ms` may fire now. If so,
    /// it has taken the turn of its account; if not, when to ask again.
    #[must_use]
    pub fn actor_timer(&self, session_id: &str, at_ms: i64, overdue: bool, now_ms: i64) -> Due {
        let account = self.session_account(session_id);
        let reconnecting = self.session_runtime_reconciliation_pending(session_id);
        // Asked and taken under one lock: actors decide side by side.
        let mut actors = self.inner.actor_sessions.lock();
        let fired = account.as_ref().and_then(|it| actors.timers.get(it));
        let timer = Timer {
            fire_at_ms: at_ms,
            not_before_ms: at_ms,
            overdue,
        };
        let now = Now::from_unix_ms(now_ms);
        let due = timer.due(now, reconnecting, fired.copied(), OVERDUE_GAP_MS);
        match due {
            Due::Fire => {
                if let Some(account) = account {
                    actors.timers.insert(account, now_ms);
                }
                due
            }
            Due::Wait { .. } if reconnecting => Due::Wait {
                until_ms: look_again(at_ms, now_ms),
            },
            Due::Wait { .. } => due,
        }
    }
}
