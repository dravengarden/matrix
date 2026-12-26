//! The slow retry of a notice that waits at a session actor after a lasting refusal, and
//! of any prompt there that the store could not record.
//!
//! Only a prompt that certainly did not leave comes back to the queue of an actor, so
//! one more try cannot send it twice. Maintenance leaves such a head alone; once an hour
//! this lets it take part in a round, with every gate and pace of the others. After
//! [`TRIES`] of them it waits until something else lets its queue go on. Nothing is
//! stored: a new Controller begins again, with a whole wait.
//!
//! Never for a session of Claude or of another protected Provider: the Hub does not repeat a refusal of the dispatcher by
//! itself, and no new way may start a worker or send a prompt there.
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use super::actor_queues::{ActorDrain, Heads};
use crate::agent_model::is_runtime_ledger_notice_cmid;

pub(super) const EVERY: Duration = Duration::from_hours(1);
pub(super) const TRIES: u32 = 10;

struct Slow {
    row: String,
    tries: u32,
    next: Instant,
    /// It takes part in this round.
    due: bool,
}

/// The last refused head of each session.
#[derive(Default)]
pub(super) struct SlowRetries(parking_lot::Mutex<HashMap<String, Slow>>);

impl SlowRetries {
    /// Let the refused prompts whose wait is over take part in this round. A gate that
    /// holds one does not use up its try.
    pub(super) fn begin_round(
        &self,
        heads: &mut Heads,
        now: Instant,
        may_retry: impl Fn(&str) -> bool,
    ) {
        let mut all = self.0.lock();
        all.retain(|session, _| heads.contains_key(session));
        for slow in all.values_mut() {
            slow.due = false;
        }
        for (session, head) in heads {
            let Some(head) = head.as_mut().filter(|head| {
                let notice = head
                    .cmid
                    .as_deref()
                    .is_some_and(is_runtime_ledger_notice_cmid);
                head.refused
                    && !head.requested
                    && !head.awaits_target
                    && (notice || head.not_stored())
                    && may_retry(session)
            }) else {
                continue;
            };
            let new = || Slow {
                row: head.row.clone(),
                tries: 0,
                next: now + EVERY,
                due: false,
            };
            let slow = all.entry(session.clone()).or_insert_with(new);
            if slow.row != head.row {
                *slow = new();
            }
            slow.due = slow.tries < TRIES && slow.next <= now;
            head.slow = slow.due;
        }
    }

    /// This one is offered now.
    pub(super) fn offered(&self, drain: &ActorDrain, now: Instant) {
        if let Some(slow) = self.0.lock().get_mut(&drain.session)
            && slow.due
            && slow.row == drain.row
        {
            slow.tries += 1;
            slow.next = now + EVERY;
            slow.due = false;
        }
    }

    /// As if the hour of each were over.
    #[cfg(test)]
    pub(super) fn end_waits(&self) {
        for slow in self.0.lock().values_mut() {
            slow.next = Instant::now();
        }
    }
}
