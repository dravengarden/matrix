//! Between the lane of moved sessions and the queue of the main Store.

use std::time::Duration;

use super::moved_lane::MovedLane;
use super::{PendingQueue, apply_store_batch_with_acks};
use crate::core::StoreWrite;
use crate::persistence::EventReducer;
use crate::store::Store;

/// How long a shutdown waits for the ledger.
const LANE_SHUTDOWN: Duration = Duration::from_secs(5);

/// Start what the lane can start, and write what it has released.
pub(super) async fn pump_lane(
    lane: &mut Option<MovedLane>,
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    let mut ok = true;
    while let Some(lane) = lane {
        let ready = lane.pump(&queue.retrying());
        if ready.is_empty() {
            break;
        }
        ok &= apply_released(lane, store, reducer, queue, ready, acks).await;
    }
    ok
}

pub(super) async fn apply_released(
    lane: &MovedLane,
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    writes: Vec<StoreWrite>,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    // The lane sees the turn ends of its sessions, so it keeps their usage.
    let metered = lane.usage_in(&writes);
    queue.ledger_clears = lane.clears_in(&writes);
    let ok = apply_store_batch_with_acks(store, reducer, queue, writes, acks).await;
    for id in metered {
        queue.passive.usage(&id, None);
    }
    ok
}

pub(super) async fn lane_changed(lane: &mut Option<MovedLane>) {
    match lane {
        Some(lane) if lane.is_active() => lane.changed().await,
        _ => std::future::pending().await,
    }
}

/// Let the lane finish what it has begun. What is not durable by the end was
/// not acknowledged.
pub(super) async fn close_lane(
    lane: &mut Option<MovedLane>,
    store: &Store,
    reducer: &mut EventReducer,
    queue: &mut PendingQueue,
    acks: Option<&crate::core::StoreAckSink>,
) -> bool {
    let until = tokio::time::Instant::now() + LANE_SHUTDOWN;
    let mut ok = true;
    loop {
        if let Some(lane) = lane {
            lane.close();
        }
        ok &= pump_lane(lane, store, reducer, queue, acks).await;
        let active = lane.as_ref().is_some_and(MovedLane::is_active);
        let changed = tokio::time::timeout_at(until, lane_changed(lane));
        if !active || changed.await.is_err() {
            return ok;
        }
    }
}
