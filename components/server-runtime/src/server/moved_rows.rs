//! The effects of a moved session's rows in the main Store.
//!
//! For a session in the main Store one transaction writes the rows and their
//! effects. The ledger commits the rows alone, so the effects follow here, in a
//! fixed order, and `sessions.next_seq` moves last
//! ([`crate::store::transcripts::NewRows`]). After a crash between any two steps
//! the next call begins at the same position. Each effect recognizes a repeat.

use crate::agent_model::Event;
use crate::core::Hub;
use crate::model::Envelope;
use crate::store::Store;
use crate::store::transcripts::{NewRow, NewRows};
use crate::task_notifications::Occurrence;

use super::background_jobs::lifecycle_incidents::{
    announce_lifecycle_incident, record_lifecycle_incident,
};
use super::notifications::occurrence_of;
use super::workflows::reconcile::{notify_prompt_echoes_committed, notify_turn_ends_committed};

/// Whether a turn has just ended in this process, or a start finds that it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    Live,
    AtStart,
}

/// Bring the main Store up to the end of the session's ledger. After an error
/// the position is the old one; try again.
pub async fn apply(store: &Store, session_id: &str, seen: Seen) -> anyhow::Result<()> {
    let Some(new) = store.new_rows(session_id).await? else {
        if seen == Seen::AtStart && store.restored_behind_ledger(session_id).await? {
            store.settle_restore(session_id).await?;
        }
        return Ok(());
    };
    for step in STEPS {
        #[cfg(test)]
        tests::crash_before(*step)?;
        run(*step, store, session_id, &new, seen).await?;
    }
    // Only hints for work that also looks for itself.
    let id = || session_id.to_owned();
    notify_prompt_echoes_committed(new.prompts.iter().map(|seq| (id(), *seq)).collect());
    let ends = new.rows.iter().filter_map(|row| match &row.envelope.event {
        Event::TurnEnd { stop_reason, .. } => Some((id(), row.envelope.seq, stop_reason.clone())),
        _ => None,
    });
    notify_turn_ends_committed(ends.collect());
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// States of managed-call notices.
    Notices,
    CacheFacts,
    /// Those in the ledger came with their rows, and the owner is told here.
    Incidents,
    /// Notifications and the position, in one commit.
    Settle,
}

const STEPS: &[Step] = &[
    Step::Notices,
    Step::CacheFacts,
    Step::Incidents,
    Step::Settle,
];

/// The main Store forgot in a restore whom it told, so nobody is told of these
/// rows again. The rows and incidents themselves stay readable.
async fn restored(store: &Store, session_id: &str, seen: Seen) -> anyhow::Result<bool> {
    Ok(seen == Seen::AtStart && store.restored_behind_ledger(session_id).await?)
}

async fn run(
    step: Step,
    store: &Store,
    session_id: &str,
    new: &NewRows,
    seen: Seen,
) -> anyhow::Result<()> {
    match step {
        // The position it returns is its own: it does not count events without
        // a row, and rows that came after `new` do not hurt.
        Step::Notices => store
            .project_moved_notices(session_id, new.from)
            .await
            .map(|_| ()),
        Step::CacheFacts => {
            for row in &new.rows {
                if matches!(row.envelope.event, Event::TurnEnd { .. }) {
                    let live = seen == Seen::Live;
                    store
                        .project_turn_end(session_id, row.envelope.seq, live)
                        .await?;
                }
            }
            Ok(())
        }
        Step::Incidents => {
            let tell = !restored(store, session_id, seen).await?;
            let stored = store.rows_bring_incidents().await?;
            for NewRow { at_ms, envelope } in &new.rows {
                if stored {
                    announce_lifecycle_incident(store, envelope, *at_ms, tell).await?;
                } else {
                    record_lifecycle_incident(store, envelope, *at_ms, tell).await?;
                }
            }
            Ok(())
        }
        Step::Settle => {
            let mut occurrences = Vec::new();
            let at_start = seen == Seen::AtStart;
            let silent = restored(store, session_id, seen).await?;
            for NewRow { at_ms, envelope } in new.rows.iter().chain(&new.ended).filter(|_| !silent)
            {
                occurrences.extend(occurrence(envelope).map(|one| (one, *at_ms)));
            }
            store
                .settle_new_rows(session_id, new, &occurrences, super::now_ms(), at_start)
                .await
        }
    }
}

/// The same occurrence, with the same key, as from the event itself. The row of
/// a subagent has the sequence of its first event; the key needs the one that
/// ended it.
fn occurrence(row: &Envelope) -> Option<Occurrence> {
    let mut event = row.clone();
    if let Event::Update { update } = &row.event {
        event.seq = update["terminalSeq"].as_u64()?;
    }
    occurrence_of(&event)
}

const BEHIND: &str = "The latest output of this session is not stored yet; try again later";

/// Wait until every row of a moved session has its effects in the main Store,
/// before the session is trashed or copied. A held session is refused, and so is
/// one whose rows are not applied in time.
pub(super) async fn settled(hub: &Hub, store: &Store, session_id: &str) -> Result<(), String> {
    if !hub.output_is_in_ledger(session_id) {
        return Ok(());
    }
    if let Some(reason) = hub.history_unavailable(session_id) {
        return Err(reason.into());
    }
    let barrier = hub.session_store_barrier(session_id).ok_or(BEHIND)?;
    let limit = std::time::Duration::from_secs(10);
    let passed = tokio::time::timeout(limit, barrier).await;
    if !matches!(passed, Ok(Ok(Ok(true)))) {
        return Err(BEHIND.into());
    }
    if !matches!(store.pending_clear(session_id).await, Ok(None)) {
        return Err(BEHIND.into());
    }
    match store.new_rows(session_id).await {
        Ok(None) => Ok(()),
        Ok(Some(_)) => Err(BEHIND.into()),
        Err(error) => {
            tracing::warn!(session = session_id, error = %format!("{error:#}"), "the rows of a moved session cannot be compared");
            Err(BEHIND.into())
        }
    }
}

/// A deletion waits in the store queue behind the rows of the session. Those of
/// a held session never come, so its deletion is refused at once. Those of a
/// paused one do. The owner can give a broken one up (`broken_session`).
pub(super) fn may_delete(hub: &Hub, session_id: &str) -> Result<(), String> {
    match hub.history_unavailable(session_id) {
        Some(reason)
            if hub.output_is_in_ledger(session_id)
                && !hub.output_is_paused(session_id)
                && !hub.output_is_abandoned(session_id) =>
        {
            Err(reason.into())
        }
        _ => Ok(()),
    }
}

/// Before the Hub restores its sessions: apply what a crash left behind. A
/// session that cannot be brought up to date is held, and the others start. One
/// that is left out keeps its rows as they are.
pub async fn catch_up(store: &Store) -> anyhow::Result<Vec<String>> {
    let left_out = store.left_out_sessions().await?;
    let mut behind = Vec::new();
    for id in store.moved_sessions().await? {
        let left_out = left_out.get(&id);
        if left_out.is_some_and(|left_out| !store.is_run_by_actor(left_out)) {
            continue;
        }
        if let Err(error) = apply(store, &id, Seen::AtStart).await {
            tracing::error!(session = %id, error = %format!("{error:#}"), "the rows of a moved session are not applied");
            behind.push(id);
        }
    }
    Ok(behind)
}

#[cfg(test)]
#[path = "moved_rows_tests.rs"]
mod tests;
