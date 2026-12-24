//! Ordered Clear settlement and the committed native fence.
use super::*;

pub(super) async fn apply_clear_events(
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    write: &StoreWrite,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    let StoreWrite::ClearEvents {
        session_id,
        ack_id,
        fence,
        ..
    } = write
    else {
        return true;
    };
    let drain = queue
        .drain_barrier(store, reducer, acks, Some(session_id))
        .await;
    if queue.is_quarantined(session_id) {
        fail_write_ack(write, acks, QUARANTINED_WRITE_ERROR);
        return false;
    }
    if queue.has_uncommitted_for(session_id) {
        if let (Some(id), Some(acks)) = (ack_id, acks) {
            acks.complete(
                *id,
                Err("Clear aborted: earlier pending writes could not be flushed".to_owned()),
            );
        }
        return false;
    }
    // Settled by the writer: a Clear that committed is reset here, before
    // its acknowledgement and before any later write of the session; one
    // whose outcome stays unknown quarantines only its session.
    use super::super::clear_settlement::ClearOutcome;
    let attempt = async {
        let attempt = super::super::clear_settlement::attempt_clear(store, write).await;
        #[cfg(test)]
        if matches!(
            attempt,
            super::super::clear_settlement::Attempt::Committed(_)
        ) && super::super::clear_settlement::lose_reply(session_id)
        {
            return super::super::clear_settlement::Attempt::Unconfirmed;
        }
        attempt
    };
    let outcome = super::super::clear_settlement::commit_clear(store, session_id, attempt).await;
    let committed = matches!(
        outcome,
        ClearOutcome::Committed(_) | ClearOutcome::Recovered
    );
    let reply = match outcome {
        ClearOutcome::Committed(_) | ClearOutcome::Recovered => {
            reducer.clear_session(session_id);
            queue.clear_dropped_session(session_id);
            if let (Some(id), Some(acks), Some((key, _))) = (ack_id, acks, fence) {
                match outcome
                    .fence(super::super::clear_settlement::recovered_fence(store, key))
                    .await
                {
                    Some(value) => acks.complete_clear_fence(*id, value),
                    None => {
                        queue.quarantine_session(session_id, reducer, Some(acks));
                        acks.complete(
                            *id,
                            Err(super::super::clear_settlement::CLEAR_OUTCOME_UNKNOWN.to_owned()),
                        );
                        return false;
                    }
                }
            }
            if queue.ledger_clears.contains(session_id) {
                return drain.all_ok;
            }
            Ok(true)
        }
        ClearOutcome::NotCommitted => Err("Clear was not saved".to_owned()),
        ClearOutcome::Unknown => {
            queue.quarantine_session(session_id, reducer, acks);
            Err(super::super::clear_settlement::CLEAR_OUTCOME_UNKNOWN.to_owned())
        }
    };
    if let (Some(id), Some(acks)) = (ack_id, acks) {
        acks.complete(*id, reply);
    }
    drain.all_ok && committed
}
