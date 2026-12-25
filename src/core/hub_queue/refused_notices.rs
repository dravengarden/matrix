//! The brake for a notice that the Machine or its worker refused.
//!
//! Such a notice goes back to the front of its queue, because it certainly did not
//! leave. It then waits before its next try, longer after each refusal, whatever
//! drains the queue meanwhile. After [`TRIES`] refusals it waits for a person or for
//! its Machine to connect again. Without them a changed session gives it one try an
//! hour at most, because a refused try changes the session itself. The count stays as
//! long as the notice does. Only this notice waits: other rows pass it, and prompts of
//! a person always go first. Nothing is stored, so a new Controller begins again, with
//! the first wait.

use std::collections::HashSet;
use std::time::Duration;

use tokio::time::Instant;

use super::*;

const FIRST_WAIT: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const TRIES: u32 = 10;
/// Between two tries after a notice was given up, if only its session changed.
const QUIET: Duration = Duration::from_hours(1);

const GIVEN_UP: &str = "A notice was refused 10 times. It stays in the queue and is tried again when its machine reconnects or you send a message.";

pub(in crate::core) struct Refused {
    tries: u32,
    /// When it was refused last, or when its waits began again.
    at: Instant,
    /// When it may leave again. None: it was given up.
    next: Option<Instant>,
}

impl Refused {
    fn waits(&self) -> bool {
        self.next.is_none_or(|next| next > Instant::now())
    }
}

/// The wait after so many refusals.
fn wait_after(tries: u32) -> Option<Duration> {
    let doubled = FIRST_WAIT.saturating_mul(1 << tries.saturating_sub(1).min(16));
    (tries < TRIES).then_some(doubled.min(LONGEST_WAIT))
}

fn of_a_person(row: &QueuedMessage) -> bool {
    let (origin, by) = (row.origin.as_ref(), row.initiator.as_ref());
    crate::prompt_origin::compute_dispatch_origin(origin, by).is_owner()
}

impl Hub {
    /// The Machine or its worker refused this notice, and it did not leave. Said
    /// before the notice is back in the queue, so that nothing sends it at once.
    pub fn note_notice_refused(&self, session_id: &str, cmid: &str) {
        // Without a runtime nothing would end the wait.
        if tokio::runtime::Handle::try_current().is_err() || self.is_actor_session(session_id) {
            return;
        }
        self.forget_refusals_of_gone_notices();
        let now = Instant::now();
        let wait = {
            let mut claims = self.inner.notice_claims.lock();
            let key = (session_id.to_owned(), cmid.to_owned());
            let refused = claims.refused.entry(key).or_insert(Refused {
                tries: 0,
                at: now,
                next: None,
            });
            refused.tries += 1;
            refused.at = now;
            let wait = wait_after(refused.tries);
            refused.next = wait.map(|wait| now + wait);
            wait
        };
        match wait {
            Some(wait) => self.offer_after(session_id, vec![cmid.to_owned()], wait),
            None => self.broadcast_error(Some(session_id.to_owned()), GIVEN_UP.to_owned()),
        }
    }

    /// Notices that are neither queued nor on their way are over. One that was just
    /// refused may still be on its way back into its queue.
    fn forget_refusals_of_gone_notices(&self) {
        let old = |refused: &Refused| refused.at.elapsed() > LONGEST_WAIT;
        let mut gone: HashSet<_> = {
            let claims = self.inner.notice_claims.lock();
            let old = claims.refused.iter().filter(|(_, refused)| old(refused));
            old.map(|(key, _)| key.clone()).collect()
        };
        if gone.is_empty() {
            return;
        }
        let sessions = self.inner.sessions.lock();
        gone.retain(|(session, cmid)| {
            let Some(s) = sessions.get(session) else {
                return true;
            };
            let queued = s.queue.iter().any(|row| row.cmid.as_ref() == Some(cmid));
            // Only a notice in flight can still be refused.
            !queued && !s.in_flight
        });
        drop(sessions);
        let mut claims = self.inner.notice_claims.lock();
        claims.refused.retain(|key, _| !gone.contains(key));
    }

    /// The session changed. A refused try does that too, so this gives a notice that
    /// was given up one try, and only a long time after the last one.
    pub(in crate::core) fn session_changed_for_notices(&self, session_id: &str) {
        self.begin_waits_again(session_id, TRIES - 1, |refused| {
            refused.next.is_none() && refused.at.elapsed() >= QUIET
        });
    }

    /// Its Machine connected again: a notice that was given up begins anew. A shorter
    /// wait goes on as it is.
    pub fn machine_returned_for_notices(&self, session_id: &str) {
        self.begin_waits_again(session_id, 0, |refused| refused.next.is_none());
    }

    /// The owner sent something: every notice that waits begins again.
    pub(in crate::core) fn person_acted_for_notices(&self, session_id: &str) {
        self.begin_waits_again(session_id, 0, |_| true);
    }

    fn begin_waits_again(&self, session_id: &str, tries: u32, which: impl Fn(&Refused) -> bool) {
        let at = Instant::now();
        let next = Some(at + FIRST_WAIT);
        let mut begun = Vec::new();
        let mut claims = self.inner.notice_claims.lock();
        for ((session, cmid), refused) in &mut claims.refused {
            if session == session_id && which(refused) {
                *refused = Refused { tries, at, next };
                begun.push(cmid.clone());
            }
        }
        drop(claims);
        if !begun.is_empty() {
            self.offer_after(session_id, begun, FIRST_WAIT);
        }
    }

    /// Offer these notices once after their wait. A session that sleeps is woken as
    /// for a new notice, with the same gates; otherwise its queue goes on.
    fn offer_after(&self, session_id: &str, notices: Vec<String>, wait: Duration) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let inner = Arc::downgrade(&self.inner);
        let session_id = session_id.to_owned();
        runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(inner) = inner.upgrade() {
                let hub = Hub { inner };
                let woken = |cmid: &String| hub.wake_queued_call_notice(&session_id, cmid);
                if !notices.iter().any(woken) {
                    hub.try_drain(&session_id);
                }
            }
        });
    }

    /// Whether this notice was refused and has to let others go first: its wait is not
    /// over, or a person's prompt is queued.
    pub(super) fn refused_notice_stays(&self, s: &Session, cmid: &str) -> bool {
        let claims = self.inner.notice_claims.lock();
        let refused = claims.refused.get(&(s.meta.id.clone(), cmid.to_owned()));
        refused.is_some_and(|refused| refused.waits() || s.queue.iter().any(of_a_person))
    }

    /// Whether nothing but refused notices is queued. A new prompt passes them.
    pub(super) fn only_refused_notices(&self, s: &Session) -> bool {
        let mut rows = s.queue.iter();
        let stays = |cmid: &String| self.refused_notice_stays(s, cmid);
        !s.queue.is_empty() && rows.all(|row| row.cmid.as_ref().is_some_and(stays))
    }

    /// Let the first row that may leave pass the refused notices before it, and
    /// return where it was. None: all rows wait. A person who asks for the notice
    /// itself does not wait.
    pub(super) fn pass_refused_notices(&self, s: &mut Session, asked: bool) -> Option<usize> {
        let at = {
            let claims = self.inner.notice_claims.lock();
            let refused = |row: &QueuedMessage| {
                let key = (s.meta.id.clone(), row.cmid.clone()?);
                claims.refused.get(&key)
            };
            let Some(head) = s.queue.first().filter(|head| refused(head).is_some()) else {
                return Some(0);
            };
            let at = if s.queue.iter().any(of_a_person) {
                s.queue.iter().position(|row| refused(row).is_none())
            } else {
                let waits = |row| refused(row).is_some_and(Refused::waits);
                s.queue.iter().position(|row| !waits(row))
            };
            if asked && (head.explicit.is_some() || at.is_none()) {
                return Some(0);
            }
            at?
        };
        let row = s.queue.remove(at);
        s.queue.insert(0, row);
        Some(at)
    }

    /// A person asked for this notice, and it leaves now: it begins anew.
    pub(super) fn asked_notice_leaves(&self, session_id: &str, cmid: &str) {
        let key = (session_id.to_owned(), cmid.to_owned());
        self.inner.notice_claims.lock().refused.remove(&key);
    }
}

/// Undo [`Hub::pass_refused_notices`] when the row does not leave after all.
pub(super) fn undo_pass(s: &mut Session, at: usize) {
    if at > 0 {
        let row = s.queue.remove(0);
        s.queue.insert(at, row);
    }
}

#[cfg(test)]
#[path = "refused_notices_tests.rs"]
mod tests;
