//! Controller-authoritative native conversation purge (`PurgeNativeConversation`),
//! serialized under the per-account fence gate and `auth_candidates` launch lock,
//! gated on confirmed writer exit, durable per-operation journaling, and
//! descriptor-confined removal.

use super::*;
use crate::machine_plugins::native_profile::purge::{
    NativePurgeDispatchResult, NativePurgeOpState, PURGED_ALL_HOMES,
};
use crate::provider_account::{
    NativeConversationPurgeObservation, NativeConversationPurgeOutcome,
    NativeConversationPurgeRequest,
};
use std::sync::atomic::{AtomicBool, Ordering};

// Finish before the Controller's 30s RPC timeout; do not queue a long
// series of stale purges behind a busy account.
const ATTEMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);
const GUARD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) fn spawn(
    providers: Arc<MachinePluginStore>,
    durable_state: crate::machine_broker::DurableStateView,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    request_id: String,
    purge: NativeConversationPurgeRequest,
) {
    // R3-F1: Advance the per-operation monotonic attempt fence synchronously
    // on the command reader before spawning so an earlier queued dispatch can
    // never outrace a newer attempt into unlinking or reporting `Busy`.
    if !providers.fence_native_purge_attempt(&purge.operation_id, purge.attempt) {
        let _ = events.send(MachineEvent::NativeConversationPurged {
            request_id,
            observation: None,
            detail: Some(format!(
                "purge attempt {} is invalid or superseded for {}",
                purge.attempt, purge.operation_id
            )),
        });
        return;
    }
    tokio::spawn(run(providers, durable_state, events, request_id, purge));
}

async fn run(
    providers: Arc<MachinePluginStore>,
    durable_state: crate::machine_broker::DurableStateView,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    request_id: String,
    purge: NativeConversationPurgeRequest,
) {
    let (observation, detail) =
        match bounded(ATTEMPT_TIMEOUT, execute(&providers, &durable_state, &purge)).await {
            NativePurgeDispatchResult::Observation(obs) => (Some(obs), None),
            NativePurgeDispatchResult::Uncertain(detail) => (None, Some(detail)),
        };
    let _ = events.send(MachineEvent::NativeConversationPurged {
        request_id,
        observation,
        detail,
    });
}

async fn bounded(
    timeout: std::time::Duration,
    operation: impl std::future::Future<Output = NativePurgeDispatchResult>,
) -> NativePurgeDispatchResult {
    tokio::time::timeout(timeout, operation)
        .await
        .unwrap_or_else(|_| {
            NativePurgeDispatchResult::Uncertain(
                "native purge attempt timed out; retry required".into(),
            )
        })
}

fn validate_purge_request(purge: &NativeConversationPurgeRequest) -> Option<String> {
    if purge.operation_id.trim().is_empty() || purge.source_session_id.trim().is_empty() {
        return Some("operation_id and source_session_id are required".into());
    }
    if purge.provider_id != "antigravity" {
        return Some(format!(
            "native conversation purge unsupported for provider {}",
            purge.provider_id
        ));
    }
    if purge.account_id.is_default() {
        return Some("named account required".into());
    }
    let Ok(parsed) = uuid::Uuid::parse_str(&purge.native_conversation_id) else {
        return Some("native_conversation_id must be a canonical UUID".into());
    };
    if parsed.hyphenated().to_string() != purge.native_conversation_id {
        return Some("native_conversation_id must be canonical lowercase hyphenated UUID".into());
    }
    None
}

async fn read_prior_purge_state(
    providers: &Arc<MachinePluginStore>,
    purge: &NativeConversationPurgeRequest,
) -> Result<Option<NativePurgeOpState>, Box<NativePurgeDispatchResult>> {
    let providers_journal = Arc::clone(providers);
    let purge_journal = purge.clone();
    match tokio::task::spawn_blocking(move || {
        providers_journal.read_native_purge_op_state(&purge_journal)
    })
    .await
    {
        Ok(Ok(state)) => Ok(state),
        Ok(Err(error)) => {
            let msg = format!("{error:#}");
            if msg.contains("scope mismatch") {
                Err(Box::new(NativePurgeDispatchResult::Observation(
                    NativeConversationPurgeObservation {
                        request: purge.clone(),
                        outcome: NativeConversationPurgeOutcome::Refused,
                        detail: Some(msg),
                    },
                )))
            } else {
                Err(Box::new(NativePurgeDispatchResult::Uncertain(format!(
                    "native purge op journal check failed: {msg}"
                ))))
            }
        }
        Err(error) => Err(Box::new(NativePurgeDispatchResult::Uncertain(format!(
            "native purge op journal join error: {error}"
        )))),
    }
}

async fn execute(
    providers: &Arc<MachinePluginStore>,
    durable_state: &crate::machine_broker::DurableStateView,
    purge: &NativeConversationPurgeRequest,
) -> NativePurgeDispatchResult {
    let refused = |detail: String| {
        NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
            request: purge.clone(),
            outcome: NativeConversationPurgeOutcome::Refused,
            detail: Some(detail),
        })
    };
    let busy = |detail: String| {
        NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
            request: purge.clone(),
            outcome: NativeConversationPurgeOutcome::Busy,
            detail: Some(detail),
        })
    };
    if let Some(reason) = validate_purge_request(purge) {
        return refused(reason);
    }

    let attempt_deadline = std::time::Instant::now() + ATTEMPT_TIMEOUT;
    let account_gate = providers.lock_account_fence_gate(&purge.account_id).await;
    if !providers.is_current_native_purge_attempt(&purge.operation_id, purge.attempt) {
        return NativePurgeDispatchResult::Uncertain(format!(
            "purge attempt {} superseded before execution",
            purge.attempt
        ));
    }

    // Reconcile any persisted operation journal BEFORE checking live writers:
    // an already-completed operation replays `Purged` immediately, while an
    // interrupted `started` operation must NEVER report `Busy`.
    let prior_state = match read_prior_purge_state(providers, purge).await {
        Ok(state) => state,
        Err(early) => return *early,
    };
    if prior_state == Some(NativePurgeOpState::Completed) {
        return NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
            request: purge.clone(),
            outcome: NativeConversationPurgeOutcome::Purged,
            detail: Some(PURGED_ALL_HOMES.into()),
        });
    }
    let already_started = prior_state == Some(NativePurgeOpState::Started);
    let defer_or_uncertain = |detail: String| {
        if already_started
            || !providers.can_publish_native_purge_busy(&purge.operation_id, purge.attempt)
        {
            NativePurgeDispatchResult::Uncertain(format!(
                "purge operation cannot safely release claim; {detail}"
            ))
        } else {
            busy(detail)
        }
    };

    // Fast pre-check before arming the account purge guard so busy accounts
    // defer without briefly rejecting concurrent session starts.
    match durable_state
        .native_conversation_writer_quiesced(
            &purge.provider_id,
            &purge.account_id,
            &purge.source_session_id,
            &purge.native_conversation_id,
        )
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            return defer_or_uncertain(format!(
                "account writers for {} are not yet quiesced",
                purge.source_session_id
            ));
        }
        Err(error) => {
            return defer_or_uncertain(format!("writer quiescence check failed: {error:#}"));
        }
    }

    // R5-M6: Reconcile any abandoned same-boot `usage-unit.json` under the
    // account observation lock before entering the blocking purge check; defer
    // immediately if a live usage collector holds that lock.
    match providers
        .try_reconcile_direct_usage_unit_if_idle(&purge.account_id)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            return defer_or_uncertain(
                "native usage collector for account is currently active".into(),
            );
        }
        Err(error) => {
            return defer_or_uncertain(format!(
                "direct native usage unit reconciliation failed: {error:#}"
            ));
        }
    }

    // Keep slow usage-unit reconciliation and the initial writer scan outside
    // the guard. A final scan is still required to close the launch race.
    let deadline = (std::time::Instant::now() + GUARD_TIMEOUT).min(attempt_deadline);
    bounded(GUARD_TIMEOUT, async {
        // Hold the purge guard across final writer revalidation and blocking unlink
        // so no worker launch, adoption, reconnect, or auth/usage probe can race.
        let Some(purge_guard) = providers.try_acquire_native_purge_guard(&purge.account_id) else {
            return NativePurgeDispatchResult::Uncertain("launch serialization busy".into());
        };
        if !providers.is_current_native_purge_attempt(&purge.operation_id, purge.attempt) {
            return NativePurgeDispatchResult::Uncertain(format!(
                "purge attempt {} superseded before purge guard revalidation",
                purge.attempt
            ));
        }
        match durable_state
            .native_conversation_writer_quiesced(
                &purge.provider_id,
                &purge.account_id,
                &purge.source_session_id,
                &purge.native_conversation_id,
            )
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                return defer_or_uncertain(format!(
                    "account writers for {} became active before purge",
                    purge.source_session_id
                ));
            }
            Err(error) => {
                return defer_or_uncertain(format!(
                    "writer quiescence revalidation failed: {error:#}"
                ));
            }
        }

        blocking_unlink(providers, purge, deadline, (account_gate, purge_guard)).await
    })
    .await
}

async fn blocking_unlink(
    providers: &Arc<MachinePluginStore>,
    purge: &NativeConversationPurgeRequest,
    deadline: std::time::Instant,
    guards: impl Send + 'static,
) -> NativePurgeDispatchResult {
    let providers_blocking = Arc::clone(providers);
    let purge_blocking = purge.clone();
    // A queued blocking task must not own a guard indefinitely. If it has
    // started, cancellation only requests a stop: it retains both fences
    // until it has stopped touching files.
    let handoff = BlockingHandoff::new(guards);
    let pending = Arc::clone(&handoff.pending);
    let cancelled = Arc::clone(&handoff.cancelled);
    match tokio::task::spawn_blocking(move || {
        let Some(_guards) = pending.lock().take() else {
            return Ok(NativePurgeDispatchResult::Uncertain(
                "purge cancelled before unlink".into(),
            ));
        };
        providers_blocking.purge_native_conversation_until(&purge_blocking, deadline, &cancelled)
    })
    .await
    {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
                request: purge.clone(),
                outcome: NativeConversationPurgeOutcome::Refused,
                detail: Some(format!("{error:#}")),
            })
        }
        Err(error) => {
            NativePurgeDispatchResult::Uncertain(format!("purge task join error: {error}"))
        }
    }
}

/// The async caller owns the queued fences until the blocking worker takes
/// them. Dropping the caller releases queued fences immediately and asks a
/// running worker to stop at its next filesystem checkpoint.
struct BlockingHandoff<G> {
    pending: Arc<parking_lot::Mutex<Option<G>>>,
    cancelled: Arc<AtomicBool>,
}

impl<G> BlockingHandoff<G> {
    fn new(guards: G) -> Self {
        Self {
            pending: Arc::new(parking_lot::Mutex::new(Some(guards))),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl<G> Drop for BlockingHandoff<G> {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.pending.lock().take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_account::ProviderAccountId;

    #[tokio::test]
    async fn purge_guard_released_on_error_cancellation_and_timeout() {
        let root = tempfile::tempdir().unwrap();
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(root.path()));
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let attempt = || async {
            let _guard = store.acquire_native_purge_guard(&account);
            assert!(store.ensure_no_native_purge_active(&account).is_err());
            NativePurgeDispatchResult::Uncertain("writer revalidation failed".into())
        };
        assert!(matches!(
            attempt().await,
            NativePurgeDispatchResult::Uncertain(_)
        ));
        assert!(store.ensure_no_native_purge_active(&account).is_ok());

        let task = {
            let store = Arc::clone(&store);
            let account = account.clone();
            let (started, acquired) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(async move {
                let _guard = store.acquire_native_purge_guard(&account);
                started.send(()).unwrap();
                std::future::pending::<()>().await;
            });
            acquired.await.unwrap();
            task
        };
        assert!(store.ensure_no_native_purge_active(&account).is_err());
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(store.ensure_no_native_purge_active(&account).is_ok());

        let result = bounded(std::time::Duration::from_millis(10), async {
            let _guard = store.acquire_native_purge_guard(&account);
            std::future::pending().await
        })
        .await;
        assert!(
            matches!(result, NativePurgeDispatchResult::Uncertain(detail) if detail.contains("timed out"))
        );
        assert!(store.ensure_no_native_purge_active(&account).is_ok());
    }

    #[test]
    fn cancelled_blocking_handoff_releases_queued_guard_but_not_running_guard() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(root.path());
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let handoff = BlockingHandoff::new(store.acquire_native_purge_guard(&account));
        let pending = Arc::clone(&handoff.pending);
        drop(handoff);
        assert!(pending.lock().is_none());
        assert!(store.ensure_no_native_purge_active(&account).is_ok());

        let handoff = BlockingHandoff::new(store.acquire_native_purge_guard(&account));
        let running = handoff.pending.lock().take().unwrap();
        let cancelled = Arc::clone(&handoff.cancelled);
        drop(handoff);
        assert!(cancelled.load(Ordering::Acquire));
        assert!(store.ensure_no_native_purge_active(&account).is_err());
        drop(running);
        assert!(store.ensure_no_native_purge_active(&account).is_ok());
    }
}
