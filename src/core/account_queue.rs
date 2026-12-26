//! The queue of one protected account (Stage 8 of `chg-n24pzc-hub-sunset`). While
//! an actor's prompt waits, leaves or runs there, prompts of the account leave one at
//! a time in the order in which they asked, those of the Hub too, and never beside
//! more turns than ever ran. Without actors nothing changes for the Hub's prompts.
//!
//! Nobody waits in here. Who may not leave yet keeps its place and asks again: the
//! lane of the actors and session maintenance do, every second or two. A place that
//! was not asked for in [`KEPT`] is free, so a prompt that was held, paused or
//! deleted meanwhile stops nobody.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use parking_lot::Mutex;
use tokio::time::Instant;

use super::{Hub, Status};
use crate::{
    account_protection::{self, TURNS_SIDE_BY_SIDE},
    provider_account::ProviderAccountId,
};

type Account = (String, String);

/// Many rounds of whoever asks again.
const KEPT: Duration = Duration::from_secs(30);

struct Place {
    session: String,
    /// The message or the effect. Another prompt of the session has to line up again.
    prompt: String,
    actor: bool,
    asked: Instant,
}

#[derive(Default)]
struct Line {
    waiting: VecDeque<Place>,
    /// Prompts that are on their way to the Machine's connection.
    leaving: usize,
    leaving_actors: usize,
}

type Lines = Mutex<HashMap<Account, Line>>;

#[derive(Default)]
pub(super) struct AccountQueues {
    lines: Arc<Lines>,
    /// The prompt of the superagent that waits for a session, by its message ID.
    supervised: Mutex<HashMap<String, String>>,
}

/// Held until the prompt is with the Machine's connection. Empty for an account
/// without a queue.
#[must_use]
pub struct Leaves(Option<(Arc<Lines>, Account, bool)>);

impl Drop for Leaves {
    fn drop(&mut self) {
        let Some((lines, account, actor)) = self.0.take() else {
            return;
        };
        if let Some(line) = lines.lock().get_mut(&account) {
            line.leaving -= 1;
            line.leaving_actors -= usize::from(actor);
        }
    }
}

impl Hub {
    /// A place for each prompt that is being sent. The dispatcher and the
    /// prompts of session actors take theirs from the same ones.
    #[must_use]
    pub fn dispatch_places(&self) -> Arc<tokio::sync::Semaphore> {
        Arc::clone(&self.inner.dispatch_places)
    }

    /// The account whose prompts leave in one queue, if this session has one.
    #[must_use]
    pub fn queued_account(&self, session_id: &str) -> Option<Account> {
        let account = self.session_account(session_id)?;
        let default = account.1 == ProviderAccountId::default().as_str();
        account_protection::of(&account.0, default)
            .queues_prompts()
            .then_some(account)
    }

    /// How many turns of the account run beside this session, and how many of them are
    /// of actors. A prompt on its way counts, and so does a turn whose worker was not
    /// seen yet since the start. One that has a place in the line has not left.
    fn turns_beside(&self, session_id: &str, account: &Account, line: &Line) -> (usize, usize) {
        let waits = |id: &str| line.waiting.iter().any(|place| place.session == id);
        let running: Vec<String> = {
            let sessions = self.inner.sessions.lock();
            let of_account = sessions.iter().filter(|(id, s)| {
                id.as_str() != session_id
                    && s.meta.provider == account.0
                    && s.meta.provider_account_id.as_str() == account.1
            });
            of_account
                .filter(|(id, s)| {
                    s.meta.status == Status::Busy
                        || (s.in_flight || s.dispatch_pending.is_some()) && !waits(id)
                })
                .map(|(id, _)| id.clone())
                .collect()
        };
        let actors: HashSet<String> = self.actor_sessions().into_iter().collect();
        let of_actors = running.iter().filter(|id| actors.contains(*id)).count();
        (running.len(), of_actors)
    }

    /// Whether this prompt may leave now. If not, it has a place in the line. `take`: it
    /// leaves.
    fn ask_to_leave(
        &self,
        (session_id, prompt): (&str, &str),
        actor: bool,
        take: bool,
    ) -> Option<Leaves> {
        let queues = &self.inner.account_queues.lines;
        let mut lines = queues.lock();
        let Some(account) = self.queued_account(session_id) else {
            return Some(Leaves(None));
        };
        for (other, line) in lines.iter_mut() {
            line.waiting.retain(|place| {
                let same = *other == account && place.prompt == prompt;
                place.asked.elapsed() < KEPT && (place.session != session_id || same)
            });
        }
        let line = lines.entry(account.clone()).or_default();
        let (all, of_actors) = self.turns_beside(session_id, &account, line);
        let shared = actor
            || of_actors > 0
            || line.leaving_actors > 0
            || line.waiting.iter().any(|place| place.actor);
        let place = line.waiting.iter().position(|it| it.session == session_id);
        if shared {
            let now = Instant::now();
            if let Some(place) = place {
                line.waiting[place].asked = now;
            } else {
                line.waiting.push_back(Place {
                    session: session_id.to_owned(),
                    prompt: prompt.to_owned(),
                    actor,
                    asked: now,
                });
            }
            let first = place.unwrap_or(line.waiting.len() - 1) == 0;
            if !first || line.leaving > 0 || all >= TURNS_SIDE_BY_SIDE {
                return None;
            }
        }
        if !take {
            return Some(Leaves(None));
        }
        line.waiting.retain(|place| place.session != session_id);
        line.leaving += 1;
        line.leaving_actors += usize::from(actor);
        Some(Leaves(Some((Arc::clone(queues), account, actor))))
    }

    /// Whether the prompt of an actor could leave now. `effect` names it. It keeps its
    /// place until then.
    #[must_use]
    pub fn actor_may_leave(&self, session_id: &str, effect: &str) -> bool {
        let leaves = self.ask_to_leave((session_id, effect), true, false);
        leaves.is_some()
    }

    /// The same for a prompt of the Hub, which its message names.
    #[must_use]
    pub fn prompt_may_leave(&self, session_id: &str, cmid: &str) -> bool {
        let leaves = self.ask_to_leave((session_id, cmid), false, false);
        leaves.is_some()
    }

    /// The same for the first prompt in the queue of a session of the Hub. One that never
    /// left has no name yet and is not asked about.
    #[must_use]
    pub fn head_may_leave(&self, session_id: &str) -> bool {
        let head = self.inspect_session(session_id, |s| s.queue.first()?.cmid.clone());
        head.flatten()
            .is_none_or(|cmid| self.prompt_may_leave(session_id, &cmid))
    }

    /// The prompt of an actor leaves, or None if it has to wait.
    #[must_use]
    pub fn leave_from_actor(&self, session_id: &str, effect: &str) -> Option<Leaves> {
        self.ask_to_leave((session_id, effect), true, true)
    }

    /// The same for a prompt of the Hub.
    #[must_use]
    pub fn leave_from_hub(&self, session_id: &str, cmid: &str) -> Option<Leaves> {
        self.ask_to_leave((session_id, cmid), false, true)
    }

    /// A prompt of the superagent begins to wait. Until it ends that, a Stop of the
    /// session takes it back.
    pub fn begin_supervised_wait(&self, session_id: &str, cmid: &str) {
        let mut waits = self.inner.account_queues.supervised.lock();
        waits.insert(session_id.to_owned(), cmid.to_owned());
    }

    /// Whether nobody stopped the session meanwhile.
    #[must_use]
    pub fn supervised_waits(&self, session_id: &str, cmid: &str) -> bool {
        let waits = self.inner.account_queues.supervised.lock();
        waits.get(session_id).is_some_and(|waits| waits == cmid)
    }

    /// The same at the end of the wait. A Stop after this finds the prompt on its way.
    #[must_use]
    pub fn end_supervised_wait(&self, session_id: &str, cmid: &str) -> bool {
        let mut waits = self.inner.account_queues.supervised.lock();
        let ours = waits.get(session_id).is_some_and(|waits| waits == cmid);
        ours && waits.remove(session_id).is_some()
    }

    pub(super) fn stop_supervised_wait(&self, session_id: &str) {
        let mut waits = self.inner.account_queues.supervised.lock();
        waits.remove(session_id);
    }
}

#[cfg(test)]
#[path = "account_queue_tests.rs"]
mod tests;
