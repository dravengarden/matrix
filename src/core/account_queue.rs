//! The queue of one protected account (Stage 8 of `chg-n24pzc-hub-sunset`). Its
//! prompts from session actors leave one at a time and never beside one of the
//! Hub, in the order in which they came. The Hub's own prompts wait only while an
//! actor sends one, so without actors nothing changes for them.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use parking_lot::Mutex;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};

use super::{Hub, Status};
use crate::{
    account_protection::{self, TURNS_SIDE_BY_SIDE},
    provider_account::ProviderAccountId,
};

type Account = (String, String);

#[derive(Default)]
pub(super) struct AccountQueues {
    /// Fair: who came first goes first.
    queues: Mutex<HashMap<Account, Arc<RwLock<()>>>>,
    /// Prompts of the Hub look for room one after another. Two that saw each other
    /// would both go back.
    looking: Mutex<()>,
}

impl AccountQueues {
    fn of(&self, account: &Account) -> Arc<RwLock<()>> {
        let mut queues = self.queues.lock();
        Arc::clone(queues.entry(account.clone()).or_default())
    }
}

/// Held until the prompt of an actor is with the Machine's connection. Empty for
/// an account without a queue.
#[must_use]
pub struct SentAlone {
    _turn: Option<OwnedRwLockWriteGuard<()>>,
}

/// The same for a prompt of the Hub, which leaves beside others of the Hub.
#[must_use]
pub struct SentByHub {
    _turn: Option<OwnedRwLockReadGuard<()>>,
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

    /// Whether fewer turns of the account run beside this session than ever may.
    /// A prompt on its way counts, and so does a turn whose worker was not seen yet
    /// since the start.
    #[must_use]
    pub fn has_room_for_turn(&self, session_id: &str, account: &Account) -> bool {
        self.turns_beside(session_id, account).0 < TURNS_SIDE_BY_SIDE
    }

    /// All of them, and those of actors.
    fn turns_beside(&self, session_id: &str, account: &Account) -> (usize, usize) {
        let running: Vec<String> = {
            let sessions = self.inner.sessions.lock();
            let of_account = sessions.iter().filter(|(id, s)| {
                id.as_str() != session_id
                    && s.meta.provider == account.0
                    && s.meta.provider_account_id.as_str() == account.1
            });
            of_account
                .filter(|(_, s)| {
                    s.in_flight || s.dispatch_pending.is_some() || s.meta.status == Status::Busy
                })
                .map(|(id, _)| id.clone())
                .collect()
        };
        let actors: HashSet<String> = self.actor_sessions().into_iter().collect();
        let of_actors = running.iter().filter(|id| actors.contains(*id)).count();
        (running.len(), of_actors)
    }

    /// Wait until the prompt of this actor may leave, alone. None if as many turns of
    /// the account run as ever may.
    pub async fn send_alone(&self, session_id: &str) -> Option<SentAlone> {
        loop {
            let Some(account) = self.queued_account(session_id) else {
                return Some(SentAlone { _turn: None });
            };
            let queue = self.inner.account_queues.of(&account);
            let turn = queue.write_owned().await;
            // The session may have got another account meanwhile.
            if self.queued_account(session_id).as_ref() == Some(&account) {
                let room = self.has_room_for_turn(session_id, &account);
                return room.then_some(SentAlone { _turn: Some(turn) });
            }
        }
    }

    /// Wait until the prompt of a session of the Hub may leave. `back` gives it to its
    /// queue again if turns of actors run and there is no room beside them.
    pub async fn send_by_hub<T>(
        &self,
        session_id: &str,
        request: T,
        back: impl Fn(T),
    ) -> Option<(SentByHub, T)> {
        loop {
            let Some(account) = self.queued_account(session_id) else {
                return Some((SentByHub { _turn: None }, request));
            };
            let queue = self.inner.account_queues.of(&account);
            let turn = queue.read_owned().await;
            if self.queued_account(session_id).as_ref() != Some(&account) {
                continue;
            }
            let _looking = self.inner.account_queues.looking.lock();
            let (all, of_actors) = self.turns_beside(session_id, &account);
            if of_actors > 0 && all >= TURNS_SIDE_BY_SIDE {
                back(request);
                return None;
            }
            return Some((SentByHub { _turn: Some(turn) }, request));
        }
    }
}

#[cfg(test)]
#[path = "account_queue_tests.rs"]
mod tests;
