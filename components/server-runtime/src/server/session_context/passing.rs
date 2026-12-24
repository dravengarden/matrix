//! Who gets the notices of a replaced session, once they are in the Home ledger.
//! Until then `peer_notices::handoff` moves them, and this does nothing.
//!
//! The Hub knows who has the work of a session, and `notices:<id>` keeps what it
//! was told of that. This compares the two and says what is new. The number of a
//! handoff is the last one that the actor knows, plus one: so one that was said is
//! never forgotten, and a crash before it was said changes nothing. Repeating it is
//! safe. Nothing here starts a turn.
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    time::Duration,
};

use anyhow::{Context as _, Result};

use crate::{
    server::AppState,
    store::{
        Store,
        notices::handoffs::{Handoff, Told},
    },
};

/// Two actors answer each other in far less.
const PATIENCE: Duration = Duration::from_secs(10);
const AGAIN: Duration = Duration::from_millis(100);

struct Last {
    by: Option<String>,
    revision: u64,
    /// Nothing is on its way to an earlier successor any more.
    done: bool,
}

type All = BTreeMap<String, Last>;

#[derive(Default)]
pub struct Handoffs {
    /// What the actors know. None: read it first.
    told: tokio::sync::Mutex<Option<All>>,
    /// Sessions that may be purged now.
    drained: parking_lot::Mutex<HashSet<String>>,
}

/// The Store, unless it certainly has the notices itself.
fn moved(state: &AppState) -> Option<&Store> {
    let store = state.store.as_ref()?;
    (!store.notices_are_in_main()).then_some(store)
}

/// Tell the notices of `session` who has its work, if that is new. True when
/// nothing is left to do.
async fn tell(store: &Store, told: &mut All, session: &str, by: Option<String>) -> Result<bool> {
    let last = told.get(session);
    let revision = match last {
        None if by.is_none() => return Ok(true),
        None => 1,
        Some(last) if last.by == by && last.done => return Ok(true),
        Some(last) if last.by == by => last.revision,
        Some(last) => last.revision.checked_add(1).context("no number is left")?,
    };
    let handoff = Handoff::Replaced {
        by: by.clone(),
        revision,
    };
    let done = store.notice_commands()?.handoff(session, handoff).await?;
    let last = Last { by, revision, done };
    told.insert(session.to_owned(), last);
    Ok(done)
}

impl Handoffs {
    /// Do it for `sessions` and for all those that `also` picks from what was told
    /// before, as if none of `gone` were there. True when nothing is left to do.
    async fn tell_all(
        &self,
        state: &AppState,
        store: &Store,
        sessions: &[String],
        also: impl Fn(&str, &Last) -> bool + Send,
        gone: &[String],
    ) -> Result<bool> {
        let mut told = self.told.lock().await;
        if told.is_none() {
            let Some(all) = store.told_handoffs().await? else {
                return Ok(true);
            };
            let all = all.into_iter().map(|one: Told| {
                let last = Last {
                    by: one.by,
                    revision: one.revision,
                    done: false,
                };
                (one.session, last)
            });
            *told = Some(all.collect());
        }
        let all = told.as_mut().context("they were just read")?;
        let mut these: BTreeSet<&String> = sessions.iter().collect();
        let more = all.iter().filter(|(session, last)| also(session, last));
        these.extend(more.map(|(session, _)| session));
        let these: Vec<_> = these.into_iter().cloned().collect();
        let mut done = true;
        for (session, by) in state.hub.next_hops(&these, gone) {
            match tell(store, all, &session, by).await {
                Ok(now) => done &= now,
                Err(error) => {
                    // Nobody knows whether it was stored.
                    *told = None;
                    return Err(error);
                }
            }
        }
        Ok(done)
    }
}

/// Tell the notices of `session` who has its work now. True when nothing is left to
/// do.
pub async fn follow(state: &AppState, session: &str) -> bool {
    let Some(store) = moved(state) else {
        return true;
    };
    let handoffs = &state.session_maintenance.handoffs;
    let these = [session.to_owned()];
    let told = handoffs.tell_all(state, store, &these, |_, _| false, &[]);
    told.await.unwrap_or_else(|error| {
        let error = format!("{error:#}");
        tracing::warn!(session, error, "the notices do not know yet who takes over");
        false
    })
}

/// The same for every session that was ever replaced.
pub async fn follow_all(state: &AppState) {
    let Some(store) = moved(state) else {
        return;
    };
    let handoffs = &state.session_maintenance.handoffs;
    let these = state.hub.handed_off_sessions();
    let told = handoffs.tell_all(state, store, &these, |_, _| true, &[]);
    if let Err(error) = told.await {
        let error = format!("{error:#}");
        tracing::warn!(error, "some notices do not know yet who takes over");
    }
}

/// Whether [`drain`] comes before the purge of one of these.
pub fn must_drain(state: &AppState, sessions: &[String]) -> bool {
    let drained = state.session_maintenance.handoffs.drained.lock();
    moved(state).is_some() && !sessions.iter().all(|session| drained.contains(session))
}

/// Before the purge of `sessions`: from now on nothing comes to them from a session
/// that they replaced, and nothing of theirs is on its way. Then they may be purged
/// until [`purged`] is called.
///
/// # Errors
/// Why the purge has to wait.
pub async fn drain(state: &AppState, sessions: &[String]) -> Result<(), String> {
    let Some(store) = moved(state) else {
        return Ok(());
    };
    let done = async {
        let until = tokio::time::Instant::now() + PATIENCE;
        while !is_drained(state, store, sessions).await? {
            anyhow::ensure!(
                tokio::time::Instant::now() < until,
                "a notice is still on its way to the session that took over"
            );
            tokio::time::sleep(AGAIN).await;
        }
        anyhow::Ok(())
    };
    done.await.map_err(|error| format!("{error:#}"))?;
    let mut drained = state.session_maintenance.handoffs.drained.lock();
    drained.extend(sessions.iter().cloned());
    Ok(())
}

async fn is_drained(state: &AppState, store: &Store, sessions: &[String]) -> Result<bool> {
    let handoffs = &state.session_maintenance.handoffs;
    let to_them = |_: &str, last: &Last| last.by.as_ref().is_some_and(|by| sessions.contains(by));
    if !(handoffs.tell_all(state, store, sessions, to_them, sessions)).await? {
        return Ok(false);
    }
    let commands = store.notice_commands()?;
    for session in sessions {
        // It is about now, so its number says nothing.
        let drain = Handoff::Drain { revision: 0 };
        if !commands.handoff(session, drain).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The purge of `sessions` has begun, or was refused.
pub fn purged(state: &AppState, sessions: &[String]) {
    let mut drained = state.session_maintenance.handoffs.drained.lock();
    for session in sessions {
        drained.remove(session);
    }
}

#[cfg(test)]
mod tests;
