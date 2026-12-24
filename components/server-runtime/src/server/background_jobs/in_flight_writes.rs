//! In-flight prompt atomic store writes and store-write session/ack routing helpers.

use crate::core::StoreWrite;
use crate::store::Store;

use super::NonEventWriteOutcome;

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
    let ok = outcome.is_ok();
    if let (Some(id), Some(acks)) = (ack_id, acks) {
        acks.complete(id, outcome);
    }
    if ok {
        NonEventWriteOutcome::Committed
    } else {
        NonEventWriteOutcome::RetryableFailure
    }
}

async fn retry_in_flight_pending_write(
    store: &Store,
    session_id: &str,
    queue: &[crate::core::QueuedMessage],
    drafts: &[crate::core::QueuedMessage],
    op: &crate::store::InFlightPromptOp,
) -> Result<bool, String> {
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
            Err(e) => {
                last_error = Some(e);
                tokio::time::sleep(std::time::Duration::from_millis(50 * (1 << attempt))).await;
            }
        }
    }
    let error = last_error
        .map(|e| e.to_string())
        .unwrap_or_else(|| "durable in-flight prompt write failed".to_owned());
    tracing::error!(%error, session_id, "in-flight prompt pending write exhausted retries");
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
