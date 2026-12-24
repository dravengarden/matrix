//! Durable `ScheduleWakeup` admission writes (`chg-0hf36e` §2).

use crate::core::StoreWrite;
use crate::store::Store;

/// Why a wakeup write did not commit.
pub(super) enum Failure {
    Terminal,
    Fenced,
    ForeignKey,
    Retryable,
}

/// Durable `ScheduleWakeup` admission. Its ACK reports whether the session
/// admitted the wakeup (`Ok(false)` when Trash or deletion won the race), so
/// the Hub arms the live timer only for an admitted current generation.
pub(super) async fn apply(
    store: &Store,
    write: &StoreWrite,
    ack: Option<(u64, &crate::core::StoreAckSink)>,
) -> Result<(), Failure> {
    let StoreWrite::UpsertWakeup {
        session_id,
        fire_at_ms,
        prompt,
        ..
    } = write
    else {
        return Err(Failure::Terminal);
    };
    let mut outcome = Err(Failure::Retryable);
    let mut admitted = Err("durable wakeup write failed".to_owned());
    for attempt in 0..4 {
        match store.upsert_wakeup(session_id, *fire_at_ms, prompt).await {
            Ok(accepted) => {
                admitted = Ok(accepted);
                outcome = Ok(());
                break;
            }
            Err(error) if super::fenced_writes::is_fenced(&error) => {
                tracing::error!(%error, session = %session_id, "dropping a wakeup of a session that an actor has");
                outcome = Err(Failure::Fenced);
                break;
            }
            Err(error) if crate::store::is_terminal_store_write_error(&error) => {
                tracing::error!(%error, session = %session_id, "dropping invalid wakeup write");
                outcome = Err(Failure::Terminal);
                break;
            }
            Err(error) => {
                if crate::store::is_foreign_key_violation_error(&error) {
                    outcome = Err(Failure::ForeignKey);
                }
                tracing::warn!(%error, session = %session_id, attempt, "wakeup write failed");
                tokio::time::sleep(std::time::Duration::from_millis(50 * (1 << attempt))).await;
            }
        }
    }
    if let Some((id, acks)) = ack {
        acks.complete(id, admitted);
    }
    outcome
}
