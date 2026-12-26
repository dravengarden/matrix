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

/// The turn that a timer took for its account.
#[must_use]
pub struct TimerTurn {
    account: (String, String),
    /// The turn before it.
    before: Option<Fired>,
    number: u64,
}

/// When a timer last fired for an account.
#[derive(Clone, Copy)]
pub(in crate::core) struct Fired {
    at_ms: i64,
    /// Two turns can have the same time.
    number: u64,
}

fn take(
    timers: &mut HashMap<(String, String), Fired>,
    account: (String, String),
    at_ms: i64,
) -> TimerTurn {
    let before = timers.get(&account).copied();
    let number = before.map_or(1, |fired| fired.number + 1);
    timers.insert(account.clone(), Fired { at_ms, number });
    TimerTurn {
        account,
        before,
        number,
    }
}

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
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn timer_fired_at(&self, account: &(String, String)) -> Option<i64> {
        let actors = self.inner.actor_sessions.lock();
        actors.timers.get(account).map(|fired| fired.at_ms)
    }

    /// Whether a timer that is due may fire now for its account. It is asked and the
    /// turn is taken under one lock, for the timers of the Hub and of the actors: they
    /// decide side by side.
    pub fn take_timer_turn(
        &self,
        account: Option<(String, String)>,
        timer: Timer,
        reconnecting: bool,
        now_ms: i64,
        gap_ms: i64,
    ) -> (Due, Option<TimerTurn>) {
        let mut actors = self.inner.actor_sessions.lock();
        let fired = account.as_ref().and_then(|it| actors.timers.get(it));
        let fired = fired.map(|fired| fired.at_ms);
        let due = timer.due(Now::from_unix_ms(now_ms), reconnecting, fired, gap_ms);
        let account = account.filter(|_| due == Due::Fire);
        let turn = account.map(|account| take(&mut actors.timers, account, now_ms));
        (due, turn)
    }

    /// The timer sent nothing. Its turn is free again, unless another one followed.
    pub fn return_timer_turn(&self, turn: TimerTurn) {
        let mut actors = self.inner.actor_sessions.lock();
        let present = actors.timers.get(&turn.account);
        if present.is_none_or(|fired| fired.number != turn.number) {
            return;
        }
        match turn.before {
            Some(before) => drop(actors.timers.insert(turn.account, before)),
            None => drop(actors.timers.remove(&turn.account)),
        }
    }

    /// A timer of this account fired at that time.
    pub fn timer_fired(&self, account: (String, String), at_ms: i64) {
        let mut actors = self.inner.actor_sessions.lock();
        let _turn = take(&mut actors.timers, account, at_ms);
    }

    /// Whether a timer of an actor that was due at `at_ms` may fire now. If so,
    /// it has taken the turn of its account; if not, when to ask again.
    #[must_use]
    pub fn actor_timer(&self, session_id: &str, at_ms: i64, overdue: bool, now_ms: i64) -> Due {
        let account = self.session_account(session_id);
        let reconnecting = self.session_runtime_reconciliation_pending(session_id);
        let timer = Timer {
            fire_at_ms: at_ms,
            not_before_ms: at_ms,
            overdue,
        };
        let (due, _turn) =
            self.take_timer_turn(account, timer, reconnecting, now_ms, OVERDUE_GAP_MS);
        match due {
            Due::Wait { .. } if reconnecting => Due::Wait {
                until_ms: look_again(at_ms, now_ms),
            },
            Due::Fire | Due::Wait { .. } => due,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;

    const NOW: i64 = 1_000_000;

    fn overdue() -> Timer {
        Timer::armed(NOW - 1, Now::from_unix_ms(NOW))
    }

    fn account() -> Option<(String, String)> {
        Some(("claude-code".into(), "account".into()))
    }

    fn ask(hub: &Hub, now_ms: i64) -> (Due, Option<TimerTurn>) {
        hub.take_timer_turn(account(), overdue(), false, now_ms, OVERDUE_GAP_MS)
    }

    #[test]
    fn of_many_that_ask_at_once_one_takes_the_turn() {
        for _ in 0..200 {
            let hub = Hub::new();
            let ready = Barrier::new(8);
            let ask = || {
                ready.wait();
                ask(&hub, NOW).0 == Due::Fire
            };
            let fired = std::thread::scope(|scope| {
                let asking: Vec<_> = (0..8).map(|_| scope.spawn(ask)).collect();
                let fired = asking.into_iter().map(|it| it.join().unwrap());
                fired.filter(|fired| *fired).count()
            });
            assert_eq!(fired, 1);
        }
    }

    #[test]
    fn a_turn_that_sent_nothing_is_given_back_once() {
        let hub = Hub::new();
        let (due, turn) = ask(&hub, NOW);
        assert_eq!(due, Due::Fire);
        assert!(matches!(ask(&hub, NOW).0, Due::Wait { .. }));
        hub.return_timer_turn(turn.unwrap());
        let (due, first) = ask(&hub, NOW);
        assert_eq!(due, Due::Fire, "nothing was sent");
        // One that came in time takes the next turn, at the same moment.
        hub.timer_fired(account().unwrap(), NOW);
        hub.return_timer_turn(first.unwrap());
        assert!(matches!(ask(&hub, NOW).0, Due::Wait { .. }));
        assert_eq!(ask(&hub, NOW + OVERDUE_GAP_MS).0, Due::Fire);
    }
}
