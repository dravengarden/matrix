//! The brake for a notice that the Machine or its worker refused.
//!
//! Such a notice goes back to the front of its queue, because it certainly did not
//! leave. It then waits before its next try, longer after each refusal, whatever
//! drains the queue meanwhile. After [`TRIES`] refusals in a row it waits until the
//! session changes. Only this notice waits: other rows pass it. The count is not
//! stored, so a new Controller begins it again, with the first wait.

use std::time::{Duration, Instant};

use super::*;

const FIRST_WAIT: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const TRIES: u32 = 10;

const GIVEN_UP: &str = "A notice was refused 10 times. It stays in the queue and is tried again when the session changes, its machine reconnects or you send a message.";

pub(in crate::core) struct Refused {
    tries: u32,
    /// When it may leave again. None: not before the session changes.
    next: Option<Instant>,
}

/// The wait after so many refusals in a row.
fn wait_after(tries: u32) -> Option<Duration> {
    let doubled = FIRST_WAIT.saturating_mul(1 << tries.saturating_sub(1).min(16));
    (tries < TRIES).then_some(doubled.min(LONGEST_WAIT))
}

fn waits(refused: &Refused, now: Instant) -> bool {
    refused.next.is_none_or(|next| next > now)
}

impl Hub {
    /// The Machine or its worker refused this notice, and it did not leave. Said
    /// before the notice is back in the queue, so that nothing sends it at once.
    pub fn note_notice_refused(&self, session_id: &str, cmid: &str) {
        // Without a runtime nothing would end the wait.
        if tokio::runtime::Handle::try_current().is_err() || self.is_actor_session(session_id) {
            return;
        }
        let now = Instant::now();
        let wait = {
            let mut claims = self.inner.notice_claims.lock();
            // One that left or waited behind a long turn counts anew.
            let recent = |refused: &Refused| {
                let next = refused.next;
                next.is_none_or(|next| next + LONGEST_WAIT > now)
            };
            claims.refused.retain(|_, refused| recent(refused));
            let key = (session_id.to_owned(), cmid.to_owned());
            let refused = claims.refused.entry(key).or_insert(Refused {
                tries: 0,
                next: None,
            });
            refused.tries += 1;
            let wait = wait_after(refused.tries);
            refused.next = wait.map(|wait| now + wait);
            wait
        };
        match wait {
            Some(wait) => self.drain_after(session_id, wait),
            None => self.broadcast_error(Some(session_id.to_owned()), GIVEN_UP.to_owned()),
        }
    }

    /// The session or its Machine changed: a notice that was given up may be tried
    /// again, after the first wait. A shorter wait goes on as it is.
    pub fn session_changed_for_notices(&self, session_id: &str) {
        self.begin_waits_again(session_id, |refused| refused.next.is_none());
    }

    /// The owner sent something: every notice that waits begins again.
    pub(in crate::core) fn person_acted_for_notices(&self, session_id: &str) {
        self.begin_waits_again(session_id, |_| true);
    }

    fn begin_waits_again(&self, session_id: &str, which: impl Fn(&Refused) -> bool) {
        let mut begun = false;
        let mut claims = self.inner.notice_claims.lock();
        for ((session, _), refused) in &mut claims.refused {
            if session == session_id && which(refused) {
                *refused = Refused {
                    tries: 0,
                    next: Some(Instant::now() + FIRST_WAIT),
                };
                begun = true;
            }
        }
        drop(claims);
        if begun {
            self.drain_after(session_id, FIRST_WAIT);
        }
    }

    /// An automatic drain like any other: it starts no stopped worker.
    fn drain_after(&self, session_id: &str, wait: Duration) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let inner = Arc::downgrade(&self.inner);
        let session_id = session_id.to_owned();
        runtime.spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(inner) = inner.upgrade() {
                (Hub { inner }).try_drain(&session_id);
            }
        });
    }

    pub(super) fn notice_waits(&self, session_id: &str, cmid: Option<&str>) -> bool {
        let Some(cmid) = cmid.filter(|id| crate::agent_model::is_runtime_ledger_notice_cmid(id))
        else {
            return false;
        };
        let claims = self.inner.notice_claims.lock();
        let key = (session_id.to_owned(), cmid.to_owned());
        let refused = claims.refused.get(&key);
        refused.is_some_and(|refused| waits(refused, Instant::now()))
    }

    /// Whether nothing but refused notices is queued. A new prompt passes them.
    pub(super) fn only_refused_notices(&self, s: &Session) -> bool {
        let mut rows = s.queue.iter();
        !s.queue.is_empty() && rows.all(|row| self.notice_waits(&s.meta.id, row.cmid.as_deref()))
    }

    /// Let the first row that may leave pass the refused notices before it, and
    /// return where it was. None: all rows wait. A person who asks for the notice
    /// itself ends its wait.
    pub(super) fn pass_refused_notices(
        &self,
        s: &mut Session,
        by_person: bool,
        requested: bool,
    ) -> Option<usize> {
        let id = s.meta.id.clone();
        let waiting = |row: &QueuedMessage| self.notice_waits(&id, row.cmid.as_deref());
        let Some(head) = s.queue.first().filter(|head| waiting(head)) else {
            return Some(0);
        };
        let at = s.queue.iter().position(|row| !waiting(row));
        if requested && (head.explicit.is_some() || (by_person && at.is_none())) {
            let key = (id.clone(), head.cmid.clone().unwrap_or_default());
            self.inner.notice_claims.lock().refused.remove(&key);
            return Some(0);
        }
        let at = at?;
        let row = s.queue.remove(at);
        s.queue.insert(0, row);
        Some(at)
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
mod tests {
    use super::*;

    #[test]
    fn the_waits_grow_to_a_minute_and_end() {
        let waits: Vec<_> = (1..=TRIES + 1).map(wait_after).collect();
        let seconds = [2, 4, 8, 16, 32, 60, 60, 60, 60].map(|s| Some(Duration::from_secs(s)));
        assert_eq!(waits[..9], seconds);
        assert_eq!(waits[9..], [None, None]);
    }
}
