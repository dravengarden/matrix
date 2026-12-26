//! The prompt of a call whose child belongs to a session actor. The actor keeps
//! account of it, so the runner gives it once and then only asks. Without an
//! answer it changes nothing and comes back.
use std::cell::Cell;

use anyhow::Result;

use super::{POLL, Record, Request, State, Step, Store, advance, fail};
use crate::matrix_session_rules::work::{Refusal, RoundState};
use crate::server::AppState;
use crate::server::managed_calls::moved_session::{self as moved, Round};
use crate::server::work_commands::Sessions;

const LEASE_MS: i64 = 60_000;

/// Where the prompt of a running call is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// The child belongs to the Hub, or its actor never took the prompt.
    Open,
    /// The actor has it, sends it or sent it.
    Taken,
    /// Nobody knows whether it arrived, and nobody sends it again.
    Unconfirmed,
}

pub(in crate::server::managed_calls) fn cmid(call: &str) -> String {
    format!("{}{call}", crate::core::MANAGED_CALL_CMID_PREFIX)
}

fn desk(state: &AppState, child: &str) -> Option<Sessions> {
    let actors = &state.session_maintenance.commands;
    (state.hub.is_actor_session(child)).then(|| Sessions(actors.clone()))
}

fn unanswered(record: &Record, error: &anyhow::Error) -> Step {
    let (call, error) = (&record.call_id, format!("{error:#}"));
    tracing::warn!(call, error, "a call waits for the actor of its child");
    Step::Wait(POLL)
}

/// Whether the actor of the child takes care of the prompt. `false`: the Hub has
/// the child. What the actor said is found by [`find`] in the next step.
pub(super) async fn given(
    state: &AppState,
    store: &Store,
    record: &Record,
    request: &Request,
) -> bool {
    let (child, call) = (record.child_session_id.as_str(), record.call_id.as_str());
    let Some(desk) = desk(state, child) else {
        return false;
    };
    // The Hub gave it to a worker before the session moved.
    if !state.hub.has_no_trace_of(child, &cmid(call)) {
        return true;
    }
    let deadline = super::now_ms().saturating_add(LEASE_MS);
    let given = async {
        if let Some(reason) = moved::hold_child(&desk, child, call, deadline).await? {
            return Ok(Round::Refused(reason));
        }
        moved::round(&desk, child, call, &request.prompt()).await
    };
    match given.await {
        Ok(Round::Refused(reason)) if reason != Refusal::Full && reason != Refusal::Reserved => {
            advance(state, store, record, fail("child_removed", None)).await;
        }
        Ok(_) => {}
        Err(error) => drop(unanswered(record, &error)),
    }
    true
}

/// Where the prompt is, and the cursor after which its turn can begin.
pub(super) async fn find(
    state: &AppState,
    store: &Store,
    record: &Record,
    cursor: u64,
) -> Result<(u64, Place), Step> {
    let (child, call) = (record.child_session_id.as_str(), record.call_id.as_str());
    let Some(desk) = desk(state, child) else {
        return Ok((cursor, Place::Open));
    };
    let after = |seq: u64| cursor.max(seq.saturating_sub(1));
    let round = moved::round_state(&desk, child, call).await;
    Ok(match round.map_err(|error| unanswered(record, &error))? {
        RoundState::Unknown => (cursor, Place::Open),
        RoundState::Waiting | RoundState::Sending => (cursor, Place::Taken),
        RoundState::Started { from_seq } => (after(from_seq), Place::Taken),
        // An answer to an earlier call must not be taken for this one, so only
        // its own echo shows where the turn begins.
        RoundState::Unconfirmed { .. } => match echo(state, store, record).await {
            Ok(Some(seq)) => (after(seq), Place::Taken),
            Ok(None) => (u64::MAX, Place::Unconfirmed),
            Err(error) => return Err(unanswered(record, &error)),
        },
        // Taken back, and the Controller stopped before the call had its end.
        RoundState::NeverStarted => {
            advance(state, store, record, |next| {
                if next.state == State::Stopping {
                    next.state = State::Cancelled;
                } else {
                    fail("launch_lost", None)(next);
                }
            })
            .await;
            return Err(Step::Again);
        }
    })
}

/// Whether the Hub shows the echo of the prompt, and where.
pub(super) fn shown(state: &AppState, record: &Record) -> Option<u64> {
    let (cmid, seq) = (cmid(&record.call_id), Cell::new(None));
    let child = &record.child_session_id;
    state.hub.newest_in_retained_log(child, |log| {
        let echo = log.iter().find(|row| row.cmid.as_ref() == Some(&cmid));
        seq.set(echo.map(|row| row.seq));
        None
    });
    seq.get()
}

async fn echo(state: &AppState, store: &Store, record: &Record) -> Result<Option<u64>> {
    if let Some(seq) = shown(state, record) {
        return Ok(Some(seq));
    }
    let child = &record.child_session_id;
    let cmid = cmid(&record.call_id);
    let stored = store.prompt_turn_evidence(child, &cmid).await?;
    Ok(stored.map(|evidence| evidence.echo_seq))
}

/// Take a prompt back that was not sent yet. `true` only when it certainly never
/// started.
///
/// # Errors
/// When the actor did not answer. The prompt may still leave, so the call must
/// not end yet.
pub(super) async fn take_back(state: &AppState, record: &Record) -> Result<bool, Step> {
    let (child, call) = (record.child_session_id.as_str(), record.call_id.as_str());
    let Some(desk) = desk(state, child) else {
        return Ok(state.hub.discard_managed_prompt(child, call));
    };
    let taken_back = async {
        let known = moved::round_state(&desk, child, call).await? != RoundState::Unknown;
        // One that the Hub sent before the session moved is unknown to the actor.
        let sent = !known && !state.hub.has_no_trace_of(child, &cmid(call));
        Ok(moved::drop_round(&desk, child, call).await? && !sent)
    };
    let taken_back = taken_back.await;
    taken_back.map_err(|error| unanswered(record, &error))
}

#[cfg(test)]
mod tests;
