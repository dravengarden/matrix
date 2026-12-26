//! Read-only startup observations. Each input is one committed owner answer for
//! the requested scope. No handle here can open a database, initiate a copy,
//! advance a cursor, acknowledge an event or repair a missing answer.
//!
//! Switches are independent. State part 5 must supply placed session views for
//! child tails and call sampling. I5 must supply retained facts and confirmed
//! scan positions before backfill or cache collection switches. T8 owns managed
//! export policy and its journal. Incident persistence, capture and export are
//! sinks and stay outside this interface.

use anyhow::{Result, ensure};

use super::{
    cache_events::{Attempt, Binding, CacheEvent},
    subagent_events::{ChildTail, home::Rows},
    turn_cache_facts::TurnCacheFact,
};
use crate::managed_calls::{
    lifecycle::{Record, State},
    review::NOTIFY,
};

/// A missing source (including disabled capture) gives no evidence of absence.
/// Only a successful read from the owner can establish an empty result.
#[must_use]
#[derive(Debug)]
pub enum Answer<T> {
    Missing,
    Unreadable(anyhow::Error),
    Empty,
    Present(T),
}

fn read<S, T>(source: Result<Option<S>>, query: impl FnOnce(S) -> Result<Option<T>>) -> Answer<T> {
    let source = match source {
        Ok(Some(source)) => source,
        Ok(None) => return Answer::Missing,
        Err(error) => return Answer::Unreadable(error),
    };
    match query(source) {
        Ok(Some(value)) => Answer::Present(value),
        Ok(None) => Answer::Empty,
        Err(error) => Answer::Unreadable(error),
    }
}

/// The high water covers all children in this session and worker epoch.
pub fn high_water(source: Result<Option<&Rows>>, epoch: &str) -> Answer<i64> {
    read(source, |rows| {
        Ok(rows
            .events
            .iter()
            .filter(|row| row.3 == epoch)
            .map(|row| row.4)
            .max())
    })
}

/// The latest child row and count span worker epochs, from the same snapshot.
pub fn child_tail(source: Result<Option<&Rows>>, child: &str) -> Answer<ChildTail> {
    read(source, |rows| {
        let matching = rows.events.iter().filter(|row| row.0 == child);
        let Some(last) = matching.clone().max_by_key(|row| row.1) else {
            return Ok(None);
        };
        Ok(Some(ChildTail {
            seq: last.1,
            rows: i64::try_from(matching.count())?,
            payload: serde_json::from_str(&last.5)?,
        }))
    })
}

/// Only the fields the call sampler needs. Session progress comes from the
/// corresponding committed session view, never inferred from an absent child.
#[derive(Debug)]
pub struct Call<'a> {
    pub parent: &'a str,
    pub child: &'a str,
    pub state: State,
}

/// The owner supplies the active page in admission order, before label filtering.
pub fn calls(source: Result<Option<&[Record]>>) -> Answer<Vec<Call<'_>>> {
    read(source, |records| {
        ensure!(
            records.len() <= 1000,
            "active call page exceeds the sampling bound"
        );
        let calls: Vec<_> = records
            .iter()
            .filter(|record| {
                !record.state.terminal() && record.labels.get(NOTIFY).is_some_and(|v| v == "parent")
            })
            .map(|record| Call {
                parent: &record.placement.parent_session_id,
                child: &record.child_session_id,
                state: record.state,
            })
            .collect();
        Ok((!calls.is_empty()).then_some(calls))
    })
}

/// Facts from a single bounded backfill page. Only the scanner owns the
/// cursor and completion flag. Filtering can leave an intermediate page empty.
pub fn turns(
    source: Result<Option<&[(String, TurnCacheFact)]>>,
) -> Answer<&[(String, TurnCacheFact)]> {
    read(source, |facts| {
        ensure!(
            facts.len() <= 1000,
            "turn page exceeds the startup scan bound"
        );
        Ok((!facts.is_empty()).then_some(facts))
    })
}

/// Read the first request for a turn from the owner's ordered candidate page.
/// Validate both candidates before deciding whether the first is unambiguous.
pub fn first_request(
    source: Result<Option<&[CacheEvent]>>,
    binding: &Binding,
    turn: &str,
) -> Answer<Attempt> {
    read(source, |events| {
        ensure!(events.len() <= 2, "unexpected request page size");
        let mut attempts = events.iter().map(|event| -> Result<Attempt> {
            ensure!(
                event.session_id == binding.session
                    && event.owner_user_id == binding.owner
                    && event.agent_no == binding.agent_no
                    && event.provider == binding.provider
                    && event.account_id == binding.account
                    && event.turn_id.as_deref() == Some(turn)
                    && event.kind == "request_observed"
                    && event.event_id.starts_with("attempt:"),
                "request page outside the observed binding"
            );
            let attempt: Attempt = serde_json::from_str(&event.payload)?;
            ensure!(
                attempt.valid()
                    && attempt.role == "parent"
                    && attempt.cowboy_turn.as_deref() == Some(turn)
                    && attempt.start_ms == event.at_ms
                    && event.native_session_id.as_ref() == Some(&attempt.native),
                "inconsistent request evidence"
            );
            Ok(attempt)
        });
        let first = attempts.next().transpose()?;
        let next = attempts.next().transpose()?;
        let Some(first) = first else { return Ok(None) };
        ensure!(
            binding.native.as_deref() == Some(&first.native)
                && first.index == Some(1)
                && next.is_none_or(|next| next.start_ms > first.start_ms),
            "first cache request is not established"
        );
        Ok(Some(first))
    })
}

#[cfg(test)]
mod tests;
