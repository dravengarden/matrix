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
pub(super) struct AccountQueues(Arc<Lines>);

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

    /// Whether the prompt of this session may leave now. If not, it has a place in the
    /// line. `take`: it leaves.
    fn ask_to_leave(&self, session_id: &str, actor: bool, take: bool) -> Option<Leaves> {
        let queues = &self.inner.account_queues.0;
        let mut lines = queues.lock();
        let Some(account) = self.queued_account(session_id) else {
            return Some(Leaves(None));
        };
        for (other, line) in lines.iter_mut() {
            line.waiting.retain(|place| {
                place.asked.elapsed() < KEPT && (*other == account || place.session != session_id)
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

    /// Whether the prompt of an actor could leave now. It keeps its place until then.
    #[must_use]
    pub fn actor_may_leave(&self, session_id: &str) -> bool {
        self.ask_to_leave(session_id, true, false).is_some()
    }

    /// The same for the first prompt in the queue of a session of the Hub.
    #[must_use]
    pub fn hub_may_leave(&self, session_id: &str) -> bool {
        self.ask_to_leave(session_id, false, false).is_some()
    }

    /// The prompt of an actor leaves, or None if it has to wait.
    #[must_use]
    pub fn leave_from_actor(&self, session_id: &str) -> Option<Leaves> {
        self.ask_to_leave(session_id, true, true)
    }

    /// The same for a prompt of the Hub.
    #[must_use]
    pub fn leave_from_hub(&self, session_id: &str) -> Option<Leaves> {
        self.ask_to_leave(session_id, false, true)
    }
}

#[cfg(test)]
#[path = "account_queue_tests.rs"]
mod tests;
