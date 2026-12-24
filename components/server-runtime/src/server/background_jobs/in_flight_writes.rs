//! In-flight prompt atomic store writes and store-write session/ack routing helpers.

use std::time::Duration;

use crate::core::StoreWrite;
use crate::store::Store;

use super::NonEventWriteOutcome;
use super::fenced_writes::{WriteError, answered, is_fenced};

pub(super) fn store_write_session_id(write: &StoreWrite) -> Option<&str> {
    write.persistence_session_id()
}

pub(super) fn store_write_ack_id(write: &StoreWrite) -> Option<u64> {
    match write {
        StoreWrite::Barrier { ack_id, .. }
        | StoreWrite::ClearEvents { ack_id, .. }
        | StoreWrite::FreezeLineagePrefix { ack_id, .. }
        | StoreWrite::UpdatePending { ack_id, .. }
        | StoreWrite::ReloadProviderWithRollback { ack_id, .. }
        | StoreWrite::MarkReloadStopAttempted { ack_id, .. }
        | StoreWrite::RollbackProvider { ack_id, .. }
        | StoreWrite::UpdatePendingInFlight { ack_id, .. }
        | StoreWrite::UpsertWakeup { ack_id, .. } => *ack_id,
        _ => None,
    }
}

pub(super) fn fail_write_ack(
    write: &StoreWrite,
    acks: Option<&crate::core::StoreAckSink>,
    reason: &str,
) {
    if let (Some(id), Some(acks)) = (store_write_ack_id(write), acks) {
        acks.complete(id, Err(reason.to_owned()));
    }
}

/// The rows of a queue save will not be stored.
pub(super) fn refuse_queue_save(write: &StoreWrite, reason: &str) {
    if let StoreWrite::UpdatePending {
        ticket: Some(ticket),
        ..
    } = write
    {
        ticket.refused(reason);
    }
}

/// How long a batch with this write waits for one more. Rows of other sessions
/// that keep coming could hold a batch open for seconds. A person waits for a
/// save with a ticket, so its batch only takes what is there already.
pub(super) const fn batch_gap(write: &StoreWrite) -> Duration {
    match write {
        StoreWrite::UpdatePending {
            ticket: Some(_), ..
        } => Duration::ZERO,
        _ => Duration::from_millis(10),
    }
}

/// Tell the Hub how an attempt to save its queue ended.
pub(super) fn answer_queue_save(write: &StoreWrite, outcome: &NonEventWriteOutcome) {
    if let StoreWrite::UpdatePending {
        ticket: Some(ticket),
        ..
    } = write
    {
        match outcome {
            NonEventWriteOutcome::Committed => ticket.stored(),
            NonEventWriteOutcome::RetryableFailure => ticket.unclear(),
            _ => {}
        }
    }
}

/// Save the queue and the drafts of a session, with what depends on them.
pub(super) async fn save_queue(store: &Store, write: &StoreWrite) -> anyhow::Result<()> {
    let StoreWrite::UpdatePending {
        session_id,
        queue,
        drafts,
        settled_notices,
        released_claims,
        retired_dispatches,
        consumed_wakeup,
        ..
    } = write
    else {
        anyhow::bail!("not a save of a queue");
    };
    let there = store
        .update_pending_consuming_wakeup(
            session_id,
            queue,
            drafts,
            settled_notices,
            released_claims,
            retired_dispatches,
            *consumed_wakeup,
        )
        .await?;
    if !there {
        refuse_queue_save(write, "its session is not in the Store");
    }
    Ok(())
}

pub(super) async fn apply_update_pending_in_flight(
    store: &Store,
    acks: Option<&crate::core::StoreAckSink>,
    session_id: &str,
    queue: &[crate::core::QueuedMessage],
    drafts: &[crate::core::QueuedMessage],
    op: &crate::store::InFlightPromptOp,
    ack_id: Option<u64>,
) -> NonEventWriteOutcome {
    let outcome = retry_in_flight_pending_write(store, session_id, queue, drafts, op).await;
    let answer = answered(&outcome);
    if let (Some(id), Some(acks)) = (ack_id, acks) {
        acks.complete(id, outcome.map_err(|error| error.reason));
    }
    answer
}

async fn retry_in_flight_pending_write(
    store: &Store,
    session_id: &str,
    queue: &[crate::core::QueuedMessage],
    drafts: &[crate::core::QueuedMessage],
    op: &crate::store::InFlightPromptOp,
) -> Result<bool, WriteError> {
    let mut last_error = None;
    for attempt in 0..4 {
        match store
            .update_pending_with_in_flight_op(session_id, queue, drafts, op)
            .await
        {
            Ok(true) => return Ok(true),
            Ok(false) => {
                if attempt > 0
                    && let crate::store::InFlightPromptOp::Salvage { receipt_key, .. } = op
                {
                    match store
                        .in_flight_prompt_receipt_seen(session_id, receipt_key)
                        .await
                    {
                        Ok(true) => return Ok(true),
                        Ok(false) => return Ok(false),
                        Err(e) => {
                            last_error = Some(e);
                            tokio::time::sleep(std::time::Duration::from_millis(
                                50 * (1 << attempt),
                            ))
                            .await;
                            continue;
                        }
                    }
                }
                return Ok(false);
            }
            Err(e) if is_fenced(&e) => {
                last_error = Some(e);
                break;
            }
            Err(e) => {
                last_error = Some(e);
                tokio::time::sleep(std::time::Duration::from_millis(50 * (1 << attempt))).await;
            }
        }
    }
    let error = WriteError::after_retries(last_error, "durable in-flight prompt write failed");
    tracing::error!(error = %error.reason, session_id, "in-flight prompt pending write exhausted retries");
    Err(error)
}

pub(super) async fn apply_in_flight_store_write(
    store: &Store,
    write: &StoreWrite,
) -> anyhow::Result<()> {
    match write {
        StoreWrite::UpdatePendingInFlight {
            session_id,
            queue,
            drafts,
            op,
            ..
        } => store
            .update_pending_with_in_flight_op(session_id, queue, drafts, op)
            .await
            .map(|_| ()),
        StoreWrite::MutateInFlightPrompts {
            session_id,
            mutation,
        } => store.mutate_in_flight_prompts(session_id, mutation).await,
        _ => Ok(()),
    }
}
