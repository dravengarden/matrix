//! What a start does with the calls that the last Controller left open.
use std::{sync::Arc, time::Duration};

use super::{AppState, Record, Store, ensure_runner};
#[cfg(test)]
use super::{Step, lost_prompt, next_step};

/// Remove restored queue rows whose call already ended or is unknown.
/// Withdrawal before a terminal write is persisted best-effort, so a crash
/// can restore such a row; no runner owns it, and it must never run.
async fn withdraw_ended(state: &AppState, store: &Store) {
    for (child, parent, call) in state.hub.queued_managed_calls() {
        match store.managed_call(&parent, &call).await {
            Ok(Some(record)) if !record.state.terminal() => {}
            Ok(_) => {
                let _ = state.hub.discard_managed_prompt(&child, &call);
            }
            // Unknown: keep it; the next start checks again.
            Err(error) => tracing::warn!(%error, call, "restored call not checked"),
        }
    }
}

/// Resume every accepted, non-terminal call after a Controller start.
pub fn recover(state: &Arc<AppState>) {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let Some(store) = state.store.clone() else {
            return;
        };
        // Before Machines reconnect, when no restored row can drain yet; and
        // again once the Hub has surely restored every session.
        withdraw_ended(&state, &store).await;
        // Wait for Machines and restored Hub sessions before reading live children.
        tokio::time::sleep(Duration::from_secs(10)).await;
        for record in open_calls(&state, &store).await {
            ensure_runner(&state, &record);
        }
        super::super::notice_delivery::recover(&state, &store).await;
        super::super::notice_delivery::watch_unanswered(&state, &store).await;
    });
}

/// The calls that need a runner, once what earlier ones left is settled.
async fn open_calls(state: &AppState, store: &Store) -> Vec<Record> {
    withdraw_ended(state, store).await;
    super::super::p10_gate::reconcile_recovered_calls(state, store).await;
    store.active_managed_calls().await.unwrap_or_else(|error| {
        tracing::warn!(%error, "managed call recovery unavailable");
        Vec::new()
    })
}

/// [`recover`] without its pauses, one call after the other, until each is over
/// or waits for something.
#[cfg(test)]
pub(in crate::server) async fn recover_until_it_waits(state: &Arc<AppState>) {
    let store = state.store.as_ref().unwrap();
    withdraw_ended(state, store).await;
    for record in open_calls(state, store).await {
        let parent = &record.placement.parent_session_id;
        let mut follow = lost_prompt::Follow::default();
        let mut steps = 0;
        loop {
            let now = store.managed_call(parent, &record.call_id).await;
            let now = now.unwrap().unwrap();
            if !matches!(
                next_step(state, store, &now, &mut follow).await,
                Step::Again
            ) {
                break;
            }
            steps += 1;
            assert!(steps < 20, "{} never waits", record.call_id);
        }
    }
    super::super::notice_delivery::recover_in(&state.hub, store).await;
}

#[cfg(test)]
mod import_tests;
