//! Prompts of the process before that nobody would see. See
//! `core::lost_handoffs` for what becomes of them.

use std::collections::HashMap;
use std::time::Duration;

use tokio::time::Instant;

use super::MACHINE_RECONNECT_SWEEP_INTERVAL;
use crate::core::{HandoffOwner, Hub, LostHandoff, SessionMeta};
use crate::runtime_router::RuntimeRouter;
use crate::store::Store;
use crate::store::transcripts::Find;

/// How long an unreadable transcript is left alone.
const UNREADABLE_RETRY: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(in crate::server) struct LostHandoffs {
    /// By session: when to read its transcript again.
    unreadable: HashMap<String, Instant>,
}

impl LostHandoffs {
    /// Settle what can be decided. When to look again, if some are left.
    /// `settled`: what the Machine reports now is all it has.
    pub(in crate::server) async fn settle(
        &mut self,
        hub: &Hub,
        store: Option<&Store>,
        router: &RuntimeRouter,
        settled: impl Fn(&str) -> bool,
    ) -> Option<Duration> {
        let mut next: Option<Duration> = None;
        for lost in hub.lost_handoffs() {
            let again = self.settle_one(hub, store, router, &settled, lost).await;
            next = match (next, again) {
                (Some(next), Some(again)) => Some(next.min(again)),
                (next, again) => next.or(again),
            };
        }
        next
    }

    async fn settle_one(
        &mut self,
        hub: &Hub,
        store: Option<&Store>,
        router: &RuntimeRouter,
        settled: &impl Fn(&str) -> bool,
        lost: LostHandoff,
    ) -> Option<Duration> {
        let session = lost.session.id.clone();
        if let Some(at) = self.unreadable.get(&session) {
            let left = at.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                return Some(left);
            }
        }
        let waits = || hub.lost_handoff_waits(&lost, &owner(router, settled, &lost.session));
        if waits() {
            return Some(MACHINE_RECONNECT_SWEEP_INTERVAL);
        }
        // Without the answer the prompt is neither delivered nor lost.
        match echoed(store, &session, lost.cmid()).await {
            Ok(true) => {
                hub.retire_lost_handoff(&lost);
                None
            }
            Ok(false) => {
                if !waits() {
                    hub.park_lost_handoff(lost);
                }
                Some(MACHINE_RECONNECT_SWEEP_INTERVAL)
            }
            Err(error) => {
                tracing::warn!(session, %error, "a lost prompt waits for its transcript");
                let again = Instant::now() + UNREADABLE_RETRY;
                self.unreadable.insert(session, again);
                Some(UNREADABLE_RETRY)
            }
        }
    }
}

pub(in crate::server) async fn echoed(
    store: Option<&Store>,
    session: &str,
    cmid: &str,
) -> anyhow::Result<bool> {
    let Some(store) = store else {
        return Ok(false);
    };
    let echo = Find {
        cmid: Some(cmid),
        limit: 1,
        ..Find::default()
    };
    let mut transcript = store.transcript(session).await?;
    Ok(!transcript.outline(&echo).await?.is_empty())
}

pub(in crate::server) fn owner(
    router: &RuntimeRouter,
    settled: &impl Fn(&str) -> bool,
    session: &SessionMeta,
) -> HandoffOwner {
    if !settled(&session.machine_id) {
        return HandoffOwner::Unknown;
    }
    router
        .runtime(&session.machine_id)
        .filter(|runtime| runtime.connected())
        .and_then(|runtime| runtime.worker_snapshot(&session.id))
        .map_or(HandoffOwner::Gone, |worker| {
            HandoffOwner::Reported(Box::new(worker))
        })
}
