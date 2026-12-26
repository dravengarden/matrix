//! Delivers committed messages, due wakes and effect results to their actors
//! as turns. An entry leaves the queue in the transaction of the turn that
//! takes it, so a crash at any point leaves it either taken or still queued.
//!
//! Sessions, the other Rust actors and Packs are served apart. A Pack can take
//! its whole deadline, and nobody else waits for that.
use std::{collections::BTreeSet, panic::AssertUnwindSafe, sync::Arc, time::Duration};

use anyhow::{Result, anyhow};
use futures::{FutureExt as _, StreamExt as _, stream::FuturesUnordered};
use matrix_codeact_runtime::bluegreen_pool::{PoolBackend, PoolError};
use serde_json::{Value, json};
use tokio::{sync::watch, task::spawn_blocking};

use super::{ActorPackExecutor, ActorRuntimeHost, Turn, names, now_ms};
use crate::actor_ledger::{
    self, BackgroundWritesPaused, Delivery, DeliveryKind, GuardRefused, LedgerBusy, LedgerReads,
    ParkedDelivery, Recipients, Source, TransitionPriority, WriteClass,
};
use crate::home_admission::{AdmissionError, AdmissionOrigin};

/// Actors of one group served at once. Each takes one entry at a time.
pub(super) const PLACES: usize = 16;
/// Turns an entry can fail before it waits for the operator.
pub(super) const MAX_ATTEMPTS: i64 = 10;
const MAX_BACKOFF_MS: i64 = 300_000;
/// Wait for a Pack, the daily budget or a backup, none of which is the
/// entry's own failure.
const UNAVAILABLE_MS: i64 = 30_000;
/// Look again even if a commit went unnoticed.
pub(super) const IDLE: Duration = Duration::from_secs(30);

/// Actors that share their places with each other only.
#[derive(Clone, Copy)]
enum Group {
    Sessions,
    /// The other actors written in Rust.
    Rust,
    Packs,
}

impl Group {
    const ALL: [Self; 3] = [Self::Sessions, Self::Rust, Self::Packs];

    fn recipients(self) -> Recipients<'static> {
        match self {
            Self::Sessions => Recipients::Of(names::session_actors()),
            Self::Rust => Recipients::Of(names::beside_sessions()),
            Self::Packs => Recipients::NotOf(names::actors()),
        }
    }
}

/// One second, doubling to five minutes.
pub(super) fn backoff_ms(attempts: i64) -> i64 {
    (1_000 << attempts.clamp(0, 20)).min(MAX_BACKOFF_MS)
}

fn message_is(error: &anyhow::Error, known: &[&str]) -> bool {
    let text = error.to_string();
    known.contains(&text.as_str())
}

/// Backups and a full disk hold everything back, for a time that others know.
pub(super) fn paused(error: &anyhow::Error) -> bool {
    error.is::<BackgroundWritesPaused>()
        || error.is::<LedgerBusy>()
        || error.is::<crate::store::task_notifications::outbox::AwaitingChoice>()
}

/// The first delay after a failure that no other input would have avoided.
pub(super) fn unavailable(error: &anyhow::Error) -> Option<i64> {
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
        || error.is::<tokio::task::JoinError>()
        || message_is(error, &["daily budget exhausted", "stale Home epoch"]))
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
                // The entry itself says it.
                source: Source::Host,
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
            let id = delivery.id;
            self.ledger
                .write_async(WriteClass::Control, move |home| home.delivery_done(id))
                .await?;
        }
        Ok(())
    }

    async fn deliver(&self, delivery: &Delivery, home_epoch: i64) -> Result<()> {
        // A panic is this entry's own failure and ends no other delivery.
        let taken = AssertUnwindSafe(self.take(delivery, home_epoch)).catch_unwind();
        let Err(error) = taken
            .await
            .unwrap_or_else(|_| Err(anyhow!("actor panicked")))
        else {
            return Ok(());
        };
        if error.is::<GuardRefused>() {
            // No failure: it keeps its place, and the next look leaves it out.
            return Ok(());
        }
        if let Some(delay) = unavailable(&error) {
            return self.unavailable(delivery, delay, &error).await;
        }
        let (attempts, delay) = if paused(&error) {
            (delivery.attempts, UNAVAILABLE_MS)
        } else {
            (delivery.attempts + 1, backoff_ms(delivery.attempts))
        };
        let park = attempts >= MAX_ATTEMPTS;
        if park {
            tracing::error!(op_id = delivery.op_id, actor = delivery.actor, %error,
                "Parked an actor delivery that keeps failing");
        } else {
            tracing::debug!(op_id = delivery.op_id, actor = delivery.actor, %error,
                "Actor delivery will be retried");
        }
        let (id, error) = (delivery.id, error.to_string());
        self.ledger
            .write_async(WriteClass::Control, move |home| {
                home.delivery_failed(id, attempts, now_ms() + delay, park, &error)
            })
            .await
    }

    /// Not the entry's own failure, but it is not tried for ever.
    async fn unavailable(
        &self,
        delivery: &Delivery,
        delay: i64,
        error: &anyhow::Error,
    ) -> Result<()> {
        let (id, text) = (delivery.id, error.to_string());
        let parked = self
            .ledger
            .write_async(WriteClass::Control, move |home| {
                home.delivery_unavailable(id, (delay, MAX_BACKOFF_MS), &text)
            })
            .await?;
        if parked {
            tracing::error!(op_id = delivery.op_id, actor = delivery.actor, %error,
                "Parked an actor delivery that was never possible");
        } else {
            tracing::debug!(op_id = delivery.op_id, actor = delivery.actor, %error,
                "Actor delivery will be retried");
        }
        Ok(())
    }

    /// Up to `PLACES` due entries of `group`, at most one per actor, and when
    /// the next one that is not due yet will be.
    async fn look(&self, group: Group) -> Result<(Vec<Delivery>, Option<i64>)> {
        let ledger = self.ledger.clone();
        spawn_blocking(move || {
            ledger.read(|db| {
                let (to, now) = (group.recipients(), now_ms());
                let due = db.due_deliveries_to(to, now, PLACES)?;
                Ok((due, db.next_delivery_after(to, now)?))
            })
        })
        .await?
    }

    /// One pass over every group, which waits for all of it. Returns how many
    /// entries were tried.
    #[cfg(test)]
    pub(crate) async fn deliver_due(&self) -> Result<usize> {
        let mut due = Vec::new();
        for group in Group::ALL {
            due.extend(self.look(group).await?.0);
        }
        let epoch = self.ledger.epoch();
        let turns = due.iter().map(|delivery| self.deliver(delivery, epoch));
        for result in futures::future::join_all(turns).await {
            result?;
        }
        Ok(due.len())
    }

    /// Returns the actor, which is then free for its next entry.
    async fn serve(&self, delivery: Delivery, home_epoch: i64) -> String {
        let mut committed = self.ledger.committed();
        if let Err(error) = self.deliver(&delivery, home_epoch).await {
            tracing::error!(op_id = delivery.op_id, actor = delivery.actor, %error,
                "Could not record a failed actor delivery");
            // It is still due. Do not spin on a ledger that takes no writes.
            let _ = tokio::time::timeout(IDLE, committed.changed()).await;
        }
        delivery.actor
    }

    /// Whoever is done makes room at once, and nobody waits for the slowest.
    async fn run_group(&self, group: Group, mut shutdown: watch::Receiver<bool>) {
        let epoch = self.ledger.epoch();
        let mut committed = self.ledger.committed();
        let mut running = FuturesUnordered::new();
        // The actors of `running`. Their entries stay due until they commit, so
        // `look` finds them again. The turns of an actor run one after another
        // anyway, but only this keeps it from taking more than one place.
        let mut served = BTreeSet::new();
        loop {
            committed.borrow_and_update();
            let mut wait = IDLE;
            if served.len() < PLACES {
                let found = tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|stop| *stop) => return,
                    found = self.look(group) => found,
                };
                match found {
                    Ok((due, next)) => {
                        // Enough for every free place, as each actor is there once.
                        for delivery in due {
                            if served.len() < PLACES && served.insert(delivery.actor.clone()) {
                                running.push(self.serve(delivery, epoch));
                            }
                        }
                        if let Some(at) = next {
                            let until = u64::try_from(at - now_ms()).unwrap_or(0);
                            wait = Duration::from_millis(until).min(IDLE);
                        }
                    }
                    Err(error) => tracing::error!(%error, "Actor delivery failed"),
                }
            }
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => return,
                Some(actor) = running.next() => {
                    served.remove(&actor);
                }
                _ = committed.changed() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
    }

    /// Run until `shutdown`. An interrupted turn commits or stays queued.
    pub(crate) async fn run_driver(self: Arc<Self>, shutdown: watch::Receiver<bool>) {
        let groups = Group::ALL.map(|group| self.run_group(group, shutdown.clone()));
        futures::future::join_all(groups).await;
    }
}

impl<B, E> ActorRuntimeHost<B, E> {
    /// Blocking.
    pub fn parked_deliveries(&self, limit: usize) -> Result<Vec<ParkedDelivery>> {
        self.ledger.read(|db| db.parked_deliveries(limit))
    }

    /// Queue a parked delivery again, or drop it. False if it is not parked.
    /// Blocking.
    pub fn resolve_parked(&self, id: i64, retry: bool) -> Result<bool> {
        self.ledger.write(WriteClass::Control, move |home| {
            home.resolve_parked(id, retry)
        })
    }

    /// Effects that were tried too often. Their outcome is unknown. Blocking.
    pub fn held_effects(&self, limit: usize) -> Result<Vec<actor_ledger::HeldEffect>> {
        self.ledger.read(|db| db.held_effects(limit))
    }

    /// Try such an effect again. Only for the operator. False if it is not held.
    /// Blocking.
    pub fn release_effect(&self, id: String) -> Result<bool> {
        self.ledger
            .write(WriteClass::Control, move |home| home.release_effect(&id))
    }

    /// What the storm guard holds or slows, and how many entries wait there.
    pub fn held(&self) -> Result<Vec<(actor_ledger::Hold, i64)>> {
        self.ledger.read(|db| {
            let held = actor_ledger::holds(db)?.into_iter();
            held.map(|hold| {
                let waiting = actor_ledger::waiting(db, &hold.actor, &hold.source)?;
                Ok((hold, waiting))
            })
            .collect()
        })
    }

    /// The alarms of the storm guard that nobody has accepted yet.
    pub fn untold(&self) -> Result<Vec<actor_ledger::Untold>> {
        self.ledger.read(actor_ledger::untold)
    }

    /// Let a hold go on, with a full balance. Only for the operator, who cannot
    /// release prompts. False if it is gone.
    pub fn release_hold(&self, id: i64) -> Result<bool> {
        self.ledger.write(WriteClass::Control, move |home| {
            Ok(home.release_hold(id)?.is_some())
        })
    }

    /// Let the automatic prompts of a session go on. Only for its owner.
    pub fn release_prompts(&self, payer: actor_ledger::PromptPayer, holds: Vec<i64>) -> Result<()> {
        self.ledger.write(WriteClass::Control, move |home| {
            home.release_prompts(&payer, &holds)?;
            Ok(())
        })
    }
}
