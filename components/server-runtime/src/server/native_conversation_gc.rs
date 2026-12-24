//! Controller-authoritative background garbage collector for hard-deleted or
//! context-renewed native conversation artifacts (starting with Antigravity
//! shared-home DBs, brain directories, and annotations).
//!
//! Reads the durable `native_conversation_purges` outbox, transactionally
//! claims each unreferenced UUID (`state = 'purging'`) so reference writers
//! cannot attach it mid-purge, re-verifies in-memory `Hub` state before the
//! first dispatch, and reconciles the exact Machine outcome before releasing
//! or settling the claim. [`lanes`] sets the pace for each account.

use super::persistence_lifetime::{ClaimExecutionLoss, PurgeClaims};
use super::*;
use crate::machine_control::NativePurgeRpcError;
use crate::provider_account::{
    NativeConversationPurgeOutcome, NativeConversationPurgeRequest, ProviderAccountId,
};
use crate::store::native_conversation_purges::{
    DEFERRED_RECHECK_MS, NativeConversationPurgeClaim, NativeConversationPurgeRecord,
    PURGE_CLAIM_LEASE_MS,
};
use lanes::{Lanes, Step};
use std::ops::ControlFlow;
use std::sync::atomic::AtomicBool;

mod lanes;

/// Native purge held: no row is claimed and no Machine is asked, for rows
/// that are already `purging` too. The outbox keeps recording. The owner
/// decides on the deletion first; `false` here starts it. This is code and not
/// a setting, so that nothing at run time can turn it off.
const HELD: bool = true;

pub(super) const STARTUP_DELAY: std::time::Duration = std::time::Duration::from_secs(10);
const SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
/// Rows read for one sweep. The oldest row of every account comes first, so
/// this bounds the accounts of a sweep and not the rows of one account.
const BATCH_LIMIT: i64 = 128;
/// Starts the detail of a Machine answer that covers every home of the account
/// (`PURGED_ALL_HOMES` in the Machine's `native_profile/purge.rs`).
const PURGED_ALL_HOMES: &str = "absent from all homes";
const BASE_BACKOFF_MS: i64 = 30_000;
const MAX_BACKOFF_MS: i64 = 15 * 60 * 1_000;

static WAKE: std::sync::LazyLock<tokio::sync::Notify> = std::sync::LazyLock::new(Default::default);

/// Wake the sweeper after hard-deletion (`purge_deleted`) commits so reclaimed
/// native artifacts are collected promptly once account writers quiesce.
pub fn nudge() {
    WAKE.notify_one();
}

fn backoff_ms(attempts: i32) -> i64 {
    let shift = u32::try_from(attempts.saturating_sub(1).clamp(0, 6)).unwrap_or(0);
    BASE_BACKOFF_MS
        .saturating_mul(1_i64 << shift)
        .min(MAX_BACKOFF_MS)
}

fn hub_has_live_reference(hub: &Hub, record: &NativeConversationPurgeRecord) -> bool {
    for meta in hub.session_list() {
        if meta.machine_id != record.machine_id
            || meta.provider != record.provider_id
            || meta.provider_account_id.as_str() != record.account_id
        {
            continue;
        }
        if meta.agent_session_id.as_deref() == Some(record.native_conversation_id.as_str()) {
            return true;
        }
        if hub
            .pending_native_fork(&meta.id)
            .is_some_and(|fork| fork.agent_session_id == record.native_conversation_id)
        {
            return true;
        }
        if hub.subagent_observations(&meta.id).is_some_and(|obs| {
            obs.items.iter().any(|(_, update)| {
                update.get("sessionId").and_then(serde_json::Value::as_str)
                    == Some(record.native_conversation_id.as_str())
            })
        }) {
            return true;
        }
    }
    false
}

struct Sweep<'a> {
    stop: Option<&'a AtomicBool>,
    claims: Option<&'a PurgeClaims>,
}

impl Sweep<'_> {
    fn stopped(&self) -> bool {
        self.stop.is_some_and(|stop| stop.load(Ordering::Acquire))
    }
}

/// The primary-runtime owner of the outbox sweep and Machine effect.
pub(super) struct NativeGc {
    store: Store,
    hub: Hub,
    machines: Arc<crate::machine_control::MachineControl>,
    lanes: parking_lot::Mutex<Lanes>,
    held: bool,
}

impl NativeGc {
    pub(super) fn new(
        store: Store,
        hub: Hub,
        machines: Arc<crate::machine_control::MachineControl>,
    ) -> Self {
        Self {
            store,
            hub,
            machines,
            lanes: parking_lot::Mutex::default(),
            held: HELD,
        }
    }

    /// The sweep as it runs once the hold is gone.
    #[cfg(test)]
    pub(super) fn released(mut self) -> Self {
        self.held = false;
        self
    }

    pub(super) fn for_state(state: &AppState) -> Option<Self> {
        Some(Self::new(
            state.store.clone()?,
            state.hub.clone(),
            state.machine_control.clone(),
        ))
    }
}

/// The hold and the outbox by class, for the operator's overview.
pub(super) async fn overview(store: Option<&Store>) -> serde_json::Value {
    let counts = match store {
        Some(store) => store.count_native_conversation_purges().await.ok(),
        None => None,
    };
    serde_json::json!({ "held": HELD, "counts": counts })
}

/// Process one bounded batch of due rows on its caller's runtime.
pub async fn sweep_once(state: &Arc<AppState>) {
    if let Some(gc) = NativeGc::for_state(state) {
        sweep(
            &gc,
            Sweep {
                stop: None,
                claims: None,
            },
        )
        .await;
    }
}

async fn sweep(gc: &NativeGc, execution: Sweep<'_>) {
    if gc.held || execution.stopped() {
        return;
    }
    let store = &gc.store;
    let now = chrono::Utc::now().timestamp_millis();
    let due = match store
        .list_due_native_conversation_purges(now, BATCH_LIMIT)
        .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "listing due native conversation purges failed");
            return;
        }
    };
    // One read of the moved sessions serves the batch, as long as they do not change.
    store.forget_named_children().await;
    for record in due {
        let lane = lanes::Key::from(&record);
        if !gc
            .lanes
            .lock()
            .open(&lane, chrono::Utc::now().timestamp_millis())
        {
            continue;
        }
        if execution.stopped() {
            break;
        }
        let ControlFlow::Continue(step) = process_record(gc, &record, &execution).await else {
            break;
        };
        gc.lanes
            .lock()
            .record(lane, step, chrono::Utc::now().timestamp_millis());
    }
}

async fn process_record(
    gc: &NativeGc,
    record: &NativeConversationPurgeRecord,
    execution: &Sweep<'_>,
) -> ControlFlow<(), Step> {
    let store = &gc.store;
    let now = chrono::Utc::now().timestamp_millis();
    let pre_claim_recovering = record.state == "purging";
    if !pre_claim_recovering && hub_has_live_reference(&gc.hub, record) {
        if execution.stopped() {
            return ControlFlow::Break(());
        }
        let _ = store
            .defer_native_conversation_purge(
                &record.operation_id,
                now.saturating_add(DEFERRED_RECHECK_MS),
                Some("referenced by live hub session"),
                now,
            )
            .await;
        return ControlFlow::Continue(Step::Skipped);
    }

    // R4-F1: Use the authoritative `recovered` disposition returned from inside
    // the locked claim transaction — NEVER the stale pre-claim due-list read —
    // for every post-claim release decision.
    if execution.stopped() {
        return ControlFlow::Break(());
    }
    let claim = if let Some(claims) = execution.claims {
        claims
            .claim(store, &record.operation_id, now, PURGE_CLAIM_LEASE_MS)
            .await
    } else {
        Ok(store
            .claim_native_conversation_purge(&record.operation_id, now, PURGE_CLAIM_LEASE_MS)
            .await)
    };
    if execution.stopped() {
        return ControlFlow::Break(());
    }
    let claim = match claim {
        Ok(claim) => claim,
        Err(ClaimExecutionLoss::Closed) => return ControlFlow::Break(()),
        Err(loss) => {
            // A lost result cannot justify dispatch, backoff, or release.
            // The next sweep rereads the same durable operation and lease.
            tracing::warn!(?loss, "native purge claim execution unavailable");
            return ControlFlow::Continue(Step::Skipped);
        }
    };
    let (claimed, recovering_claim) = match claim {
        Ok(NativeConversationPurgeClaim::Claimed { record, recovered }) => (record, recovered),
        Ok(
            NativeConversationPurgeClaim::Deferred { .. }
            | NativeConversationPurgeClaim::AlreadyClaimedOrSettled,
        ) => return ControlFlow::Continue(Step::Skipped),
        Err(error) => {
            tracing::warn!(
                operation = %record.operation_id,
                %error,
                "failed claiming native conversation purge"
            );
            let next = now.saturating_add(backoff_ms(record.attempts));
            if pre_claim_recovering {
                let _ = store
                    .keep_purge_claim_with_backoff(
                        &record.operation_id,
                        record.attempts,
                        next,
                        Some("claim lease extension error"),
                        now,
                    )
                    .await;
            } else {
                let _ = store
                    .reschedule_native_conversation_purge(
                        &record.operation_id,
                        next,
                        Some("claim error"),
                        now,
                    )
                    .await;
            }
            return ControlFlow::Continue(Step::Skipped);
        }
    };

    // Re-check in-memory Hub state on a fresh claim before the first Machine
    // dispatch so an un-flushed Hub reference aborts cleanly without ever
    // asking the Machine to unlink.
    if !recovering_claim && hub_has_live_reference(&gc.hub, &claimed) {
        let _ = store
            .release_undispatched_claim_to_deferred(
                &claimed.operation_id,
                claimed.attempts,
                now.saturating_add(DEFERRED_RECHECK_MS),
                Some("referenced by live hub session before dispatch"),
                now,
            )
            .await;
        return ControlFlow::Continue(Step::Skipped);
    }

    let Ok(account_id) = ProviderAccountId::try_from(claimed.account_id.clone()) else {
        if !recovering_claim {
            let _ = store
                .release_undispatched_claim_to_deferred(
                    &claimed.operation_id,
                    claimed.attempts,
                    now.saturating_add(DEFERRED_RECHECK_MS),
                    Some("invalid account_id"),
                    now,
                )
                .await;
        }
        return ControlFlow::Continue(Step::Skipped);
    };
    let attempt = u64::try_from(claimed.attempts).unwrap_or(0);
    let request = NativeConversationPurgeRequest {
        operation_id: claimed.operation_id.clone(),
        provider_id: claimed.provider_id.clone(),
        account_id,
        source_session_id: claimed.source_session_id.clone(),
        native_conversation_id: claimed.native_conversation_id.clone(),
        attempt,
    };
    if execution.stopped() {
        return ControlFlow::Break(());
    }
    let outcome = gc
        .machines
        .purge_native_conversation(&claimed.machine_id, &request)
        .await;
    // The attempt can take longer than the first backoff.
    let now = chrono::Utc::now().timestamp_millis();
    ControlFlow::Continue(apply_purge_result(store, &claimed, recovering_claim, outcome, now).await)
}

async fn apply_purge_result(
    store: &crate::store::Store,
    record: &NativeConversationPurgeRecord,
    recovering_claim: bool,
    result: Result<
        crate::provider_account::NativeConversationPurgeObservation,
        NativePurgeRpcError,
    >,
    now: i64,
) -> Step {
    match result {
        Ok(observation) => match observation.outcome {
            NativeConversationPurgeOutcome::Purged
                if !observation
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.starts_with(PURGED_ALL_HOMES)) =>
            {
                // An older Machine looks in `native/home` only and says
                // `Purged` when a portable login keeps the conversation
                // elsewhere. Settling would lose the only record of it.
                let _ = store
                    .release_purge_claim_to_pending(
                        &record.operation_id,
                        record.attempts,
                        now.saturating_add(DEFERRED_RECHECK_MS),
                        Some("the Machine release does not check every home of the account"),
                        now,
                    )
                    .await;
                Step::Unproven
            }
            NativeConversationPurgeOutcome::Purged => {
                tracing::info!(
                    operation = %record.operation_id,
                    machine = %record.machine_id,
                    native_id = %record.native_conversation_id,
                    "purged deleted native conversation artifacts"
                );
                let _ = store
                    .settle_native_conversation_purge(
                        &record.operation_id,
                        record.attempts,
                        "completed",
                        observation.detail.as_deref(),
                        now,
                    )
                    .await;
                Step::Answered
            }
            NativeConversationPurgeOutcome::Busy => {
                // Machine verified monotonic attempt fencing (earlier queued
                // dispatches cannot run) and absent durable `started` journal
                // before reporting `Busy`. Compare-and-set release only the
                // matching claim attempt back to `pending`.
                let expected_attempt = u64::try_from(record.attempts).unwrap_or(0);
                if observation.request.attempt == 0
                    || observation.request.attempt != expected_attempt
                {
                    let next = now.saturating_add(backoff_ms(record.attempts));
                    let _ = store
                        .keep_purge_claim_with_backoff(
                            &record.operation_id,
                            record.attempts,
                            next,
                            Some("busy observation attempt mismatch"),
                            now,
                        )
                        .await;
                    return Step::Blocked;
                }
                let next = now.saturating_add(backoff_ms(record.attempts));
                let _ = store
                    .release_purge_claim_to_pending(
                        &record.operation_id,
                        record.attempts,
                        next,
                        observation.detail.as_deref(),
                        now,
                    )
                    .await;
                Step::Blocked
            }
            NativeConversationPurgeOutcome::Refused => {
                tracing::warn!(
                    operation = %record.operation_id,
                    machine = %record.machine_id,
                    detail = ?observation.detail,
                    "machine refused native conversation purge; keeping claim fenced for inspection"
                );
                let next = now.saturating_add(MAX_BACKOFF_MS);
                let _ = store
                    .keep_purge_claim_with_backoff(
                        &record.operation_id,
                        record.attempts,
                        next,
                        observation.detail.as_deref(),
                        now,
                    )
                    .await;
                Step::Answered
            }
        },
        Err(NativePurgeRpcError::NotDispatched(detail)) if !recovering_claim => {
            // Fresh claim failed strictly before enqueue (e.g. protocol-55
            // Machine or offline before send): provably undispatched, so CAS-
            // release back to `pending` so writers are not wedged during a
            // mixed-version rollout.
            let next = now.saturating_add(backoff_ms(record.attempts));
            let _ = store
                .release_purge_claim_to_pending(
                    &record.operation_id,
                    record.attempts,
                    next,
                    Some(&detail),
                    now,
                )
                .await;
            Step::Blocked
        }
        Err(
            NativePurgeRpcError::NotDispatched(detail) | NativePurgeRpcError::Uncertain(detail),
        ) => {
            // Post-dispatch uncertainty OR pre-dispatch failure on a recovered
            // claim (an earlier attempt may have reached the Machine): keep
            // `state = 'purging'` fenced until reconciled.
            let next = now.saturating_add(backoff_ms(record.attempts));
            let _ = store
                .keep_purge_claim_with_backoff(
                    &record.operation_id,
                    record.attempts,
                    next,
                    Some(&detail),
                    now,
                )
                .await;
            Step::Blocked
        }
    }
}

/// Long-running Controller loop draining `native_conversation_purges`.
pub(super) async fn run(
    gc: NativeGc,
    stop: Arc<AtomicBool>,
    claims: Option<PurgeClaims>,
    delay: std::time::Duration,
) {
    tokio::time::sleep(delay).await;
    if gc.held {
        match gc.store.count_native_conversation_purges().await {
            Ok(counts) => tracing::warn!(?counts, "native purge held: no Machine is asked"),
            Err(error) => tracing::warn!(%error, "native purge held; counting its rows failed"),
        }
    }
    let mut tick = tokio::time::interval(SWEEP_INTERVAL);
    while !stop.load(Ordering::Acquire) {
        sweep(
            &gc,
            Sweep {
                stop: Some(&stop),
                claims: claims.as_ref(),
            },
        )
        .await;
        if stop.load(Ordering::Acquire) {
            break;
        }
        tokio::select! {
            _ = tick.tick() => {}
            () = WAKE.notified() => {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_account::NativeConversationPurgeObservation;

    #[tokio::test]
    async fn apply_purge_result_keeps_claim_fenced_on_unknown_and_refused_and_releases_on_busy() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("store.sqlite");
        let store = Store::connect(
            &format!("sqlite://{}?mode=rwc", db.display()),
            dir.path().join("artifacts"),
        )
        .await
        .unwrap();
        store.migrate().await.unwrap();
        let now = chrono::Utc::now().timestamp_millis() + 1_000;
        let acct = uuid::Uuid::new_v4().to_string();
        let conv = uuid::Uuid::new_v4().to_string();
        let mut meta = super::store_writer_tests::test_session_meta("sess-gc-apply");
        meta.provider = "antigravity".into();
        meta.provider_account_id = acct.clone().try_into().unwrap();
        meta.status = crate::core::Status::Exited;
        store.insert_session(&meta).await.unwrap();
        store
            .update_agent_session_id(&meta.id, Some(&conv))
            .await
            .unwrap();
        // The owner's Clear releases the root and enqueues a pending purge row.
        clear(&store, &meta.id).await;
        let due = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(due.len(), 1);
        let op_id = due[0].operation_id.clone();

        let claim = store
            .claim_native_conversation_purge(&op_id, now, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap();
        let NativeConversationPurgeClaim::Claimed {
            record: claimed,
            recovered: false,
        } = claim
        else {
            panic!("expected Claimed");
        };

        assert_eq!(claimed.attempts, 1);

        // R3-F9: Fresh NotDispatched (e.g. protocol-55 Machine) releases to 'pending'.
        apply_purge_result(
            &store,
            &claimed,
            false,
            Err(NativePurgeRpcError::NotDispatched(
                "Machine protocol 55 does not support PurgeNativeConversation".into(),
            )),
            now,
        )
        .await;
        let row = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(row[0].state, "pending");

        // Re-claim (attempt 2): post-dispatch Uncertain keeps claim fenced in 'purging'.
        let NativeConversationPurgeClaim::Claimed {
            record: claimed2,
            recovered: false,
        } = store
            .claim_native_conversation_purge(
                &op_id,
                i64::MAX - PURGE_CLAIM_LEASE_MS - 10,
                PURGE_CLAIM_LEASE_MS,
            )
            .await
            .unwrap()
        else {
            panic!("expected Claimed");
        };
        assert_eq!(claimed2.attempts, 2);
        apply_purge_result(
            &store,
            &claimed2,
            false,
            Err(NativePurgeRpcError::Uncertain(
                "purge task join error".into(),
            )),
            now,
        )
        .await;
        let row = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(row[0].state, "purging");

        // R3-F9: Recovered claim hitting NotDispatched stays fenced in 'purging'.
        apply_purge_result(
            &store,
            &claimed2,
            true,
            Err(NativePurgeRpcError::NotDispatched(
                "Machine is not connected".into(),
            )),
            now,
        )
        .await;
        let row = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(row[0].state, "purging");

        // R3-F1: Stale attempt 1 Busy cannot release attempt 2's active 'purging' fence.
        let req_stale = NativeConversationPurgeRequest {
            operation_id: op_id.clone(),
            provider_id: "antigravity".into(),
            account_id: acct.clone().try_into().unwrap(),
            source_session_id: meta.id.clone(),
            native_conversation_id: conv.clone(),
            attempt: 1,
        };
        apply_purge_result(
            &store,
            &claimed,
            true,
            Ok(NativeConversationPurgeObservation {
                request: req_stale,
                outcome: NativeConversationPurgeOutcome::Busy,
                detail: Some("stale busy".into()),
            }),
            now,
        )
        .await;
        let row = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(row[0].state, "purging");
        assert_eq!(row[0].attempts, 2);

        // Refused also keeps claim fenced in 'purging'.
        let req2 = NativeConversationPurgeRequest {
            operation_id: op_id.clone(),
            provider_id: "antigravity".into(),
            account_id: acct.clone().try_into().unwrap(),
            source_session_id: meta.id.clone(),
            native_conversation_id: conv.clone(),
            attempt: 2,
        };
        apply_purge_result(
            &store,
            &claimed2,
            true,
            Ok(NativeConversationPurgeObservation {
                request: req2.clone(),
                outcome: NativeConversationPurgeOutcome::Refused,
                detail: Some("symlink".into()),
            }),
            now,
        )
        .await;
        let row = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(row[0].state, "purging");

        // Matching-attempt Busy (Machine fenced earlier attempts & proved op never started) releases to 'pending'.
        apply_purge_result(
            &store,
            &claimed2,
            true,
            Ok(NativeConversationPurgeObservation {
                request: req2,
                outcome: NativeConversationPurgeOutcome::Busy,
                detail: Some("busy".into()),
            }),
            now,
        )
        .await;
        let row = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(row[0].state, "pending");

        // Re-claim (attempt 3) and settle Purged -> completed (no longer due).
        let claim3 = store
            .claim_native_conversation_purge(
                &op_id,
                i64::MAX - PURGE_CLAIM_LEASE_MS - 1,
                PURGE_CLAIM_LEASE_MS,
            )
            .await
            .unwrap();
        let NativeConversationPurgeClaim::Claimed {
            record: claimed3,
            recovered: false,
        } = claim3
        else {
            panic!("expected Claimed");
        };
        assert_eq!(claimed3.attempts, 3);
        let req3 = NativeConversationPurgeRequest {
            operation_id: op_id.clone(),
            provider_id: "antigravity".into(),
            account_id: acct.clone().try_into().unwrap(),
            source_session_id: meta.id.clone(),
            native_conversation_id: conv.clone(),
            attempt: 3,
        };
        apply_purge_result(
            &store,
            &claimed3,
            false,
            Ok(NativeConversationPurgeObservation {
                request: req3,
                outcome: NativeConversationPurgeOutcome::Purged,
                detail: Some("absent from all homes; removed from 1 homes".into()),
            }),
            now,
        )
        .await;
        let due_after = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert!(due_after.is_empty());
        meta.id.clear();
    }

    #[tokio::test]
    async fn stale_sweeper_claim_recovery_never_releases_fence_as_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("store.sqlite");
        let store = Store::connect(
            &format!("sqlite://{}?mode=rwc", db.display()),
            dir.path().join("artifacts"),
        )
        .await
        .unwrap();
        store.migrate().await.unwrap();
        let now = chrono::Utc::now().timestamp_millis() + 1_000;
        let acct = uuid::Uuid::new_v4().to_string();
        let conv = uuid::Uuid::new_v4().to_string();
        let mut meta = super::store_writer_tests::test_session_meta("sess-r4-f1");
        meta.provider = "antigravity".into();
        meta.provider_account_id = acct.clone().try_into().unwrap();
        meta.status = crate::core::Status::Exited;
        store.insert_session(&meta).await.unwrap();
        store
            .update_agent_session_id(&meta.id, Some(&conv))
            .await
            .unwrap();
        store.delete_session(&meta.id).await.unwrap();
        assert_eq!(store.purge_deleted(0).await.unwrap(), 1);

        let due = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].state, "pending");
        let op_id = due[0].operation_id.clone();

        // Sweeper B claims freshly (attempt 1 -> state='purging', recovered=false).
        let claim_b = store
            .claim_native_conversation_purge(&op_id, now, PURGE_CLAIM_LEASE_MS)
            .await
            .unwrap();
        assert!(matches!(
            claim_b,
            NativeConversationPurgeClaim::Claimed {
                record: ref r,
                recovered: false,
            } if r.attempts == 1
        ));

        // Sweeper A (holding stale due[0] with state='pending') claims after lease
        // expiry: the locked claim transaction MUST report recovered=true (attempt 2),
        // so NotDispatched keeps the claim fenced in 'purging' instead of releasing.
        let claim_a = store
            .claim_native_conversation_purge(
                &op_id,
                now + PURGE_CLAIM_LEASE_MS + 1,
                PURGE_CLAIM_LEASE_MS,
            )
            .await
            .unwrap();
        let NativeConversationPurgeClaim::Claimed {
            record: claimed_a,
            recovered: true,
        } = claim_a
        else {
            panic!("R4-F1: expected authoritative recovered=true from locked claim transaction");
        };
        assert_eq!(claimed_a.attempts, 2);
        apply_purge_result(
            &store,
            &claimed_a,
            true,
            Err(NativePurgeRpcError::NotDispatched(
                "protocol 55 machine".into(),
            )),
            now + PURGE_CLAIM_LEASE_MS + 1,
        )
        .await;
        let still_fenced = store
            .list_due_native_conversation_purges(i64::MAX, 10)
            .await
            .unwrap();
        assert_eq!(
            still_fenced[0].state, "purging",
            "R4-F1: recovered claim must stay fenced in purging on NotDispatched"
        );
    }

    async fn clear(store: &Store, id: &str) {
        let fence = format!("session_cleared_native:{id}");
        let fence = Some((fence.as_str(), &serde_json::json!([])));
        store
            .clear_conversation(id, i64::MAX, fence, None, None)
            .await
            .unwrap();
    }

    async fn store_with_purges(accounts: &[&str], rows: usize) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(
            &format!(
                "sqlite://{}?mode=rwc",
                dir.path().join("store.sqlite").display()
            ),
            dir.path().join("artifacts"),
        )
        .await
        .unwrap();
        store.migrate().await.unwrap();
        for (index, account) in accounts.iter().enumerate() {
            let mut meta =
                super::store_writer_tests::test_session_meta(&format!("sess-gc-lane-{index}"));
            meta.provider = "antigravity".into();
            meta.provider_account_id = (*account).to_owned().try_into().unwrap();
            meta.status = crate::core::Status::Exited;
            store.insert_session(&meta).await.unwrap();
            // Every Clear releases its conversation to the outbox.
            for _ in 0..rows {
                let root = uuid::Uuid::new_v4().to_string();
                store
                    .update_agent_session_id(&meta.id, Some(&root))
                    .await
                    .unwrap();
                clear(&store, &meta.id).await;
            }
        }
        (dir, store)
    }

    async fn rows(store: &Store) -> Vec<NativeConversationPurgeRecord> {
        store
            .list_due_native_conversation_purges(i64::MAX, 1_000)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn one_unavailable_account_costs_one_attempt_for_all_its_rows() {
        let accounts = [
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        ];
        let (_dir, store) = store_with_purges(&[&accounts[0], &accounts[1]], 40).await;
        assert_eq!(rows(&store).await.len(), 80);
        let gc = NativeGc::new(
            store.clone(),
            Hub::default(),
            Arc::new(crate::machine_control::MachineControl::new(
                crate::service_identity::ServiceIdentity::fixture(),
            )),
        )
        .released();
        for _ in 0..3 {
            sweep(
                &gc,
                Sweep {
                    stop: None,
                    claims: None,
                },
            )
            .await;
        }
        // No Machine is connected. Each account asked once, not once a row,
        // and a repeated wake does not ask again.
        for account in &accounts {
            let attempts: Vec<i32> = rows(&store)
                .await
                .iter()
                .filter(|row| &row.account_id == account && row.attempts > 0)
                .map(|row| row.attempts)
                .collect();
            assert_eq!(attempts, [1]);
        }
    }

    /// Rows as an older Controller left them: due, and one already `purging`.
    #[tokio::test]
    async fn while_held_no_row_is_claimed_and_no_machine_is_asked() {
        let account = uuid::Uuid::new_v4().to_string();
        let (_dir, store) = store_with_purges(&[&account], 3).await;
        let started = rows(&store).await[0].operation_id.clone();
        let now = chrono::Utc::now().timestamp_millis();
        assert!(matches!(
            store
                .claim_native_conversation_purge(&started, now + 1, 1)
                .await
                .unwrap(),
            NativeConversationPurgeClaim::Claimed { .. }
        ));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let before = rows(&store).await;
        let mut states: Vec<_> = before.iter().map(|row| row.state.as_str()).collect();
        states.sort_unstable();
        assert_eq!(states, ["pending", "pending", "purging"]);
        let machine = || {
            let machines = Arc::new(crate::machine_control::MachineControl::new(
                crate::service_identity::ServiceIdentity::fixture(),
            ));
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let machine = before[0].machine_id.clone();
            let version = crate::machine_protocol::MACHINE_PROTOCOL_VERSION;
            machines.install(machine, "fixture".into(), false, version, tx);
            (NativeGc::new(store.clone(), Hub::default(), machines), rx)
        };
        // Each start of the Controller has its own loop, and a wake sweeps again.
        for _ in 0..2 {
            let (gc, mut sent) = machine();
            let stop = Arc::new(AtomicBool::new(false));
            let loop_stop = stop.clone();
            let task = tokio::spawn(run(gc, loop_stop, None, std::time::Duration::ZERO));
            nudge();
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            assert!(
                sent.try_recv().is_err(),
                "a purge command left the Controller"
            );
            stop.store(true, Ordering::Release);
            task.abort();
            assert_eq!(rows(&store).await, before);
        }
        let shown = overview(Some(&store)).await;
        assert_eq!(shown["held"], true);
        let count = |state: &str| {
            let counts = shown["counts"].as_array().unwrap();
            let mut found = counts.iter().filter(|count| count["state"] == state);
            let count = found.next().unwrap();
            assert!(found.next().is_none());
            (count["class"].clone(), count["conversations"].clone())
        };
        assert_eq!(count("pending"), ("releasable".into(), 2.into()));
        assert_eq!(count("purging"), ("releasable".into(), 1.into()));

        // The same fixture does ask the Machine once the hold is gone.
        let (gc, mut sent) = machine();
        let gc = gc.released();
        let execution = Sweep {
            stop: None,
            claims: None,
        };
        tokio::select! {
            () = sweep(&gc, execution) => panic!("the Machine never answers"),
            command = sent.recv() => assert!(command.is_some()),
        }
    }

    #[tokio::test]
    async fn purged_by_a_release_that_misses_homes_is_not_settled() {
        let account = uuid::Uuid::new_v4().to_string();
        let (_dir, store) = store_with_purges(&[&account], 1).await;
        let operation = rows(&store).await[0].operation_id.clone();
        for (attempt, hours, detail, step, left) in [
            (1, 1, None, Step::Unproven, 1),
            (2, 8, Some("absent from all homes"), Step::Answered, 0),
        ] {
            let now = chrono::Utc::now().timestamp_millis() + hours * 3_600_000;
            let NativeConversationPurgeClaim::Claimed { record, .. } = store
                .claim_native_conversation_purge(&operation, now, PURGE_CLAIM_LEASE_MS)
                .await
                .unwrap()
            else {
                panic!("expected Claimed");
            };
            let answer = NativeConversationPurgeObservation {
                request: NativeConversationPurgeRequest {
                    operation_id: operation.clone(),
                    provider_id: record.provider_id.clone(),
                    account_id: account.clone().try_into().unwrap(),
                    source_session_id: record.source_session_id.clone(),
                    native_conversation_id: record.native_conversation_id.clone(),
                    attempt,
                },
                outcome: NativeConversationPurgeOutcome::Purged,
                detail: detail.map(Into::into),
            };
            assert_eq!(
                apply_purge_result(&store, &record, false, Ok(answer), now).await,
                step
            );
            let rows = rows(&store).await;
            assert_eq!(rows.len(), left);
            if let Some(row) = rows.first() {
                assert_eq!(row.state, "pending");
                assert_eq!(row.next_attempt_at_ms, now + DEFERRED_RECHECK_MS);
            }
        }
    }
}
