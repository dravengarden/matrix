//! Finish a Replace. The accepted message starts the new agent at once; the
//! old session may still own work: watched sub-sessions, completion notices,
//! a wakeup, or runs only it can end. What can move follows the new session
//! and the original goes to Trash when nothing is left. Every step repeats
//! safely, so a restart or a slow run only delays it. See
//! `docs/session-context.md`.
use super::*;
use crate::server::session_trash;
use std::collections::HashSet;
use std::time::Duration;

/// Recorded with the accepted receipt, so a Controller that stops before the
/// original could leave still finishes the handoff. A receipt without a kept
/// reason (the owner restored it, or an older handoff) is never retired.
pub(super) const MOVING: &str = "Its remaining work is still moving to the new session.";

const TICK: Duration = Duration::from_secs(10);
/// Let recovery re-arm the watches of the previous process first.
const STARTUP_DELAY: Duration = Duration::from_secs(20);
/// How long a Replace, a cancelled one or an explicit Trash waits for live
/// watches to move before it leaves the rest to the background pass.
const PROMPT_WAIT: Duration = Duration::from_secs(3);
const PROMPT_POLL: Duration = Duration::from_millis(50);

static WAKE: std::sync::LazyLock<tokio::sync::Notify> =
    std::sync::LazyLock::new(tokio::sync::Notify::new);

/// Part of a replaced session's work moved or ended: look again now.
pub(in crate::server) fn wake() {
    WAKE.notify_one();
}

pub async fn run(state: Arc<AppState>) {
    let mut shutdown = state.shutdown.clone();
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + STARTUP_DELAY, TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    let mut known = HashSet::new();
    loop {
        if *shutdown.borrow() {
            return;
        }
        pass(&state, &mut known).await;
        tokio::select! {
            _ = tick.tick() => {}
            () = WAKE.notified() => {}
            _ = shutdown.wait_for(|stopping| *stopping) => return,
        }
    }
}

/// Settle every replaced session once. `known` carries the last pass's set:
/// one that owns its work again runs what was held for the move.
async fn pass(state: &Arc<AppState>, known: &mut HashSet<String>) {
    state.hub.refresh_handoffs(None);
    let current: HashSet<String> = state.hub.handed_off_sessions().into_iter().collect();
    for id in &current {
        let lock = write_lock(id);
        let _guard = lock.lock().await;
        settle(state, id).await;
    }
    for id in known.difference(&current) {
        state.hub.resume_handoff_held_work(id);
    }
    passing::follow_all(state).await;
    *known = current;
}

/// Wait briefly for live watches to move, so an ordinary Replace leaves one
/// session behind rather than two. The caller holds the session's write lock.
pub(super) async fn settle_promptly(state: &Arc<AppState>, id: &str) {
    let deadline = tokio::time::Instant::now() + PROMPT_WAIT;
    loop {
        settle(state, id).await;
        if state.hub.handoff_successor(id).is_none()
            || !state.peer_watches.has_open_watch_for_sender(id)
            || tokio::time::Instant::now() >= deadline
        {
            return;
        }
        state.peer_watches.handoff_changed();
        tokio::time::sleep(PROMPT_POLL).await;
    }
}

/// An explicit Trash of a replaced session moves its work first: the new
/// session, not Trash, is where that work belongs.
pub(in crate::server) async fn before_trash(state: &Arc<AppState>, id: &str) {
    if state.hub.handoff_successor(id).is_none() {
        return;
    }
    let lock = write_lock(id);
    let _guard = lock.lock().await;
    settle_promptly(state, id).await;
}

/// The owner moved the session to Trash: a later Restore must stick.
pub(in crate::server) async fn trashed_by_owner(state: &AppState, id: &str) {
    let lock = write_lock(id);
    let _guard = lock.lock().await;
    record(state, id, None).await;
}

/// Move what can move, then retire the original once nothing is left. The
/// caller holds the session's write lock, which excludes a concurrent send,
/// cancellation or "Continue here" of the same session.
async fn settle(state: &Arc<AppState>, id: &str) {
    let Some(successor) = state.hub.handoff_successor(id) else {
        return;
    };
    // A completion held for its siblings would otherwise wait for a wave of
    // watches that just left.
    super::super::peer_notices::in_ledger::flush_for_sender(state, id);
    let relayed = match super::super::peer_notices::handoff::relay_notices(state, id, &successor)
        .await
    {
        Ok(relayed) => relayed,
        Err(error) => {
            tracing::warn!(session = %id, %successor, %error, "replaced session's notices will retry");
            false
        }
    };
    let relayed = passing::follow(state, id).await && relayed;
    let woken = state.hub.move_wakeup(id, &successor);
    let Ok(context) = crate::session_context::read(&state.hub, id) else {
        return;
    };
    let Some(kept) = context
        .delivery
        .as_ref()
        .filter(|delivery| !delivery.source_trashed)
        .and_then(|delivery| delivery.source_kept.clone())
    else {
        return;
    };
    let reason = match remaining(state, id, relayed && woken).await {
        Some(reason) => reason,
        None => match session_trash::retire_handed_off(state, id).await {
            Ok(()) => {
                record(state, id, None).await;
                if context
                    .delivery
                    .is_some_and(|delivery| delivery.returned.is_some())
                {
                    cancel::release_launching_worker(state, id);
                }
                return;
            }
            Err(reason) => format!("Trash refused it: {reason}"),
        },
    };
    if reason != kept {
        tracing::info!(session = %id, %reason, "replaced session stays out of Trash for now");
        record(state, id, Some(reason)).await;
    }
    if state.supervisor.has_live_worker(id)
        && state.hub.worker_pins(id) == Some(0)
        && matches!(
            state.hub.status(id),
            Some(crate::agent_model::Status::Running)
        )
        && let Err(reason) = state.supervisor.hibernate_session(id)
    {
        tracing::debug!(session = %id, %reason, "replaced session kept its idle worker");
    }
}

/// Why the original cannot leave yet.
async fn remaining(state: &AppState, id: &str, moved: bool) -> Option<String> {
    if let Some(store) = &state.store {
        match store.session_work(id).await {
            Ok(rows) => {
                if let Some(work) = session_trash::blocking_work(&rows) {
                    return Some(format!("It still has {work}."));
                }
            }
            Err(error) => {
                tracing::warn!(session = %id, %error, "replaced session's work is unavailable");
                return Some(MOVING.to_owned());
            }
        }
    }
    if state
        .hub
        .session_info(id)
        .is_some_and(|source| source.meta.background_tasks > 0)
    {
        return Some("Its background tasks are still running.".to_owned());
    }
    (!moved || state.peer_watches.has_open_watch_for_sender(id)).then(|| MOVING.to_owned())
}

/// Record the outcome in the receipt: `Some` keeps it open with that reason,
/// `None` closes it as trashed. The outcome itself stands, so a failed write
/// only loses the note or repeats the retirement.
async fn record(state: &AppState, id: &str, kept: Option<String>) {
    let Ok(mut context) = crate::session_context::read(&state.hub, id) else {
        return;
    };
    let Some(delivery) = context.delivery.as_mut() else {
        return;
    };
    if delivery.source_kept.is_none() {
        return;
    }
    delivery.source_trashed = kept.is_none() && delivery.returned.is_none();
    delivery.source_kept = kept;
    // A new revision makes readers of the receipt reload for it. An edit
    // the owner has not applied yet stays unapplied.
    let Some(revision) = context.revision.checked_add(1) else {
        return;
    };
    if context.applied_revision == context.revision {
        context.applied_revision = revision;
    }
    context.revision = revision;
    if let Err(reason) = save(state, id, &context).await {
        tracing::info!(session = %id, %reason, "handoff Trash outcome not recorded");
    }
}

/// An unused destination whose Replace was cancelled returns the work that
/// followed it and leaves. Returns why it had to stay for now. The caller
/// holds both write locks.
pub(super) async fn return_work(state: &Arc<AppState>, id: &str) -> Option<String> {
    if let Ok(mut context) = crate::session_context::read(&state.hub, id)
        && let Some(delivery) = context.delivery.as_mut()
        && delivery.source_kept.is_none()
    {
        delivery.source_kept = Some(MOVING.to_owned());
        if advance_applied(&mut context).is_ok()
            && let Err(reason) = save(state, id, &context).await
        {
            tracing::info!(session = %id, %reason, "cancelled handoff outcome not recorded");
        }
    }
    settle_promptly(state, id).await;
    if state.hub.session_is_trashed(id) {
        return None;
    }
    crate::session_context::read(&state.hub, id)
        .ok()
        .and_then(|context| context.delivery)
        .and_then(|delivery| delivery.source_kept)
        .or_else(|| Some(MOVING.to_owned()))
}

#[cfg(test)]
pub(super) mod tests;
