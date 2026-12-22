//! Delivers committed messages, due wakes and effect results to their actors
//! as turns. An entry leaves the queue in the transaction of the turn that
//! takes it, so a crash at any point leaves it either taken or still queued.
use std::{sync::Arc, time::Duration};

use anyhow::Result;
use matrix_codeact_runtime::bluegreen_pool::{PoolBackend, PoolError};
use serde_json::{Value, json};
use tokio::{sync::watch, task::spawn_blocking};

use super::{ActorPackExecutor, ActorRuntimeHost, Turn, now_ms};
use crate::actor_ledger::{
    BackgroundWritesPaused, Delivery, DeliveryKind, ParkedDelivery, TransitionPriority,
};
use crate::home_admission::{AdmissionError, AdmissionOrigin};

/// Actors served at once. Each takes one entry per batch.
const BATCH: usize = 16;
/// Turns an entry can fail before it waits for the operator.
pub(super) const MAX_ATTEMPTS: i64 = 10;
const MAX_BACKOFF_MS: i64 = 300_000;
/// Wait for a Pack, the daily budget or a backup, none of which is the
/// entry's own failure.
const UNAVAILABLE_MS: i64 = 30_000;
/// Look again even if a commit went unnoticed.
pub(super) const IDLE: Duration = Duration::from_secs(30);

/// One second, doubling to five minutes.
pub(super) fn backoff_ms(attempts: i64) -> i64 {
    (1_000 << attempts.clamp(0, 20)).min(MAX_BACKOFF_MS)
}

fn message_is(error: &anyhow::Error, known: &[&str]) -> bool {
    let text = error.to_string();
    known.contains(&text.as_str())
}

/// The delay after a failure that no other input would have avoided.
fn unavailable(error: &anyhow::Error) -> Option<i64> {
    if message_is(error, &["stale revision"]) {
        return Some(1_000);
    }
    let worker_gone = {
        #[cfg(target_os = "linux")]
        {
            error.is::<super::WorkerUnreachable>()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    };
    (worker_gone
        || error.is::<PoolError>()
        || error.is::<AdmissionError>()
        || error.is::<BackgroundWritesPaused>()
        || error.is::<tokio::task::JoinError>()
        || message_is(
            error,
            &[
                "daily budget exhausted",
                "reopen Home after K3 failure",
                "stale Home epoch",
            ],
        ))
    .then_some(UNAVAILABLE_MS)
}

/// The stable part of what the Pack sees. HTTP ingress refuses these types.
fn input(delivery: &Delivery) -> Result<Value> {
    let payload: Value = serde_json::from_slice(&delivery.payload)?;
    if delivery.undelivered {
        return Ok(payload);
    }
    Ok(match delivery.kind {
        DeliveryKind::Message => {
            json!({"type": "matrix.message", "from": delivery.sender, "payload": payload})
        }
        DeliveryKind::Wake => {
            json!({"type": "matrix.wake", "atMs": delivery.at_ms, "payload": payload})
        }
        DeliveryKind::Effect => json!({"type": "matrix.effect", "payload": payload}),
    })
}

impl<B: PoolBackend, E: ActorPackExecutor + 'static> ActorRuntimeHost<B, E> {
    async fn take(&self, delivery: &Delivery, home_epoch: i64) -> Result<()> {
        let receipt = self
            .turn(&Turn {
                actor: &delivery.actor,
                component: delivery.component.as_deref(),
                delivery: Some(delivery.id),
                owner_scope: &delivery.owner_scope,
                origin: AdmissionOrigin::LocalLoopback,
                home_epoch,
                op_id: &delivery.op_id,
                created_at_ms: now_ms(),
                priority: TransitionPriority::Background,
                input: input(delivery)?,
            })
            .await?;
        if receipt.replay {
            let (home, id) = (self.home.clone(), delivery.id);
            spawn_blocking(move || home.lock().writer.delivery_done(id)).await??;
        }
        Ok(())
    }

    async fn deliver(&self, delivery: &Delivery, home_epoch: i64) -> Result<()> {
        let Err(error) = self.take(delivery, home_epoch).await else {
            return Ok(());
        };
        let (attempts, delay) = match unavailable(&error) {
            Some(delay) => (delivery.attempts, delay),
            None => (delivery.attempts + 1, backoff_ms(delivery.attempts)),
        };
        let park = attempts >= MAX_ATTEMPTS;
        if park {
            tracing::error!(op_id = delivery.op_id, actor = delivery.actor, %error,
                "Parked an actor delivery that keeps failing");
        } else {
            tracing::debug!(op_id = delivery.op_id, actor = delivery.actor, %error,
                "Actor delivery will be retried");
        }
        let (home, id) = (self.home.clone(), delivery.id);
        spawn_blocking(move || {
            home.lock().writer.delivery_failed(
                id,
                attempts,
                now_ms() + delay,
                park,
                &error.to_string(),
            )
        })
        .await?
    }

    /// Deliver one bounded batch, at most one entry per actor. Returns how
    /// many were tried.
    pub async fn deliver_due(&self) -> Result<usize> {
        let home = self.home.clone();
        let (epoch, due) = spawn_blocking(move || -> Result<_> {
            let writer = &home.lock().writer;
            Ok((writer.epoch()?, writer.due_deliveries(now_ms(), BATCH)?))
        })
        .await??;
        let turns = due.iter().map(|delivery| self.deliver(delivery, epoch));
        for result in futures::future::join_all(turns).await {
            result?;
        }
        Ok(due.len())
    }

    async fn until_next_delivery(&self) -> Duration {
        let home = self.home.clone();
        let next = spawn_blocking(move || home.lock().writer.next_delivery_at()).await;
        match next {
            Ok(Ok(Some(at))) => {
                Duration::from_millis(u64::try_from(at - now_ms()).unwrap_or(0)).min(IDLE)
            }
            _ => IDLE,
        }
    }

    /// Run until `shutdown`. An interrupted turn commits or stays queued.
    pub(crate) async fn run_driver(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        let mut committed = self.committed.subscribe();
        loop {
            committed.borrow_and_update();
            let pass = async {
                match self.deliver_due().await {
                    Ok(0) => self.until_next_delivery().await,
                    Ok(_) => Duration::ZERO,
                    Err(error) => {
                        tracing::error!(%error, "Actor delivery failed");
                        IDLE
                    }
                }
            };
            let wait = tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => return,
                wait = pass => wait,
            };
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => return,
                _ = committed.changed() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
    }
}

impl<B, E> ActorRuntimeHost<B, E> {
    /// Blocking.
    pub fn parked_deliveries(&self, limit: usize) -> Result<Vec<ParkedDelivery>> {
        self.home.lock().writer.parked_deliveries(limit)
    }

    /// Queue a parked delivery again, or drop it. False if it is not parked.
    /// Blocking.
    pub fn resolve_parked(&self, id: i64, retry: bool) -> Result<bool> {
        let resolved = self.home.lock().writer.resolve_parked(id, retry)?;
        self.committed.send_replace(());
        Ok(resolved)
    }
}
