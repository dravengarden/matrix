//! The lane for the prompts of sessions. Packs' prompts leave one at a time
//! with a pause between them. A session's prompt already passed its queue, and
//! its handler asks the same gates as the Hub's dispatcher, so here at most one
//! leaves per session, and the Hub and the lane share one limit. Of an account
//! with a queue, one prompt leaves at a time, in the order of the ledger.
//!
//! The lane offers each prompt to its handler once. What the handler refuses,
//! and what waits here for any other reason, goes back to the session's queue
//! as certainly not sent. Only a new decision of the session offers it again.
//! That holds for prompts of an earlier process as well, so a restart sends
//! none by itself.
//!
//! Prompts to Anthropic do not leave here, whoever asks: those sessions move
//! last (`chg-n24pzc-hub-sunset`, Stage 8).
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, Result};
use futures::future::BoxFuture;
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    task::JoinSet,
    time::Instant,
};

use super::{
    ActorRuntimeHost,
    driver::IDLE,
    scheduler::{EffectHandler, EffectHandlers, EffectReply, EffectRequest, Lane, POLL},
};
use crate::{
    actor_ledger::{EffectOutcome, ScheduledEffect},
    supervisor::p10::EgressVendor,
};

/// Prompts read from the ledger at once. If all of them wait for others, twice as many
/// are read: they must not hide the ones behind them.
pub(super) const BATCH: usize = 512;

/// Between two looks whether the queue of the account lets the prompt leave.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// Least time from a refusal to the next offer, for the session and, when the
/// account refused, for all its sessions. It is the pace at which session
/// maintenance retries, so no wake of the queue can be faster.
pub(super) const AGAIN: Duration = Duration::from_secs(2);

/// Longest wait at a stop for prompts that began to leave. The Hub's dispatcher
/// has the same time before the stop reports it as late.
pub(crate) const STOP_WAIT: Duration = Duration::from_secs(5);

/// Set in the result of a refusal that comes from the account.
pub const ACCOUNT_REFUSED: &str = "account_refused";

/// Whose prompt it is, from the session's live record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub provider: String,
    pub account: String,
}

/// When a session or an account last refused.
#[derive(Default)]
struct Refusals(Mutex<HashMap<String, Instant>>);

impl Refusals {
    fn recent(&self, key: &str) -> bool {
        (self.0.lock().get(key)).is_some_and(|at| at.elapsed() < AGAIN)
    }

    fn note(&self, key: String) {
        let mut refusals = self.0.lock();
        refusals.retain(|_, at| at.elapsed() < AGAIN);
        refusals.insert(key, Instant::now());
    }
}

/// Set in the result when the reason goes away by itself, or when nothing
/// refused the prompt. Without it the refusal is lasting.
pub const PASSES: &str = "passes";

/// Set in the result of a prompt that was refused before anything was asked of a
/// Machine. Only then does the session get back what it paid.
pub const UNSTARTED: &str = "unstarted";

/// Why the lane does not even ask the handler.
struct Stays {
    reason: &'static str,
    passes: bool,
}

impl Stays {
    const fn lasting(reason: &'static str) -> Self {
        let passes = false;
        Self { reason, passes }
    }

    const fn unoffered(reason: &'static str) -> Self {
        let passes = true;
        Self { reason, passes }
    }

    fn reply(&self) -> EffectReply {
        EffectReply {
            outcome: EffectOutcome::NotApplied,
            actual_minor: 0,
            result: json!({"reason": self.reason, PASSES: self.passes, UNSTARTED: true}),
        }
    }
}

/// The handler of one effect as the lane lets it act.
struct Offer {
    handler: Arc<dyn EffectHandler>,
    refusals: Arc<Refusals>,
    /// Not offered by this decision of the session.
    stale: bool,
    shutdown: watch::Receiver<bool>,
    place: Mutex<Option<OwnedSemaphorePermit>>,
}

impl Offer {
    /// Why the handler is not even asked.
    fn stays(&self, session: &str, line: Option<&Line>) -> Option<Stays> {
        let Some(line) = line else {
            return Some(Stays::lasting("the session is not known"));
        };
        if EgressVendor::from_provider(&line.provider) == EgressVendor::Anthropic {
            return Some(Stays::lasting(
                "prompts to Anthropic do not leave through the session actor yet",
            ));
        }
        if *self.shutdown.borrow() {
            return Some(Stays::unoffered("the Controller is stopping"));
        }
        if self.stale {
            return Some(Stays::unoffered(
                "the prompt was not sent when it was decided",
            ));
        }
        (self.refusals.recent(session) || self.refusals.recent(&line.account_key()))
            .then_some(Stays::unoffered("refused a moment ago"))
    }
}

impl Line {
    fn account_key(&self) -> String {
        format!("account {} {}", self.provider, self.account)
    }
}

impl EffectHandler for Offer {
    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let session = request.actor.clone();
            let line = self.handler.line(&request);
            if let Some(stays) = self.stays(&session, line.as_ref()) {
                return Ok(stays.reply());
            }
            let place = self.place.lock().take();
            let place = place.context("this prompt was offered before")?;
            let reply = self.handler.dispatch_from(request, place).await?;
            if reply.outcome == EffectOutcome::NotApplied {
                self.refusals.note(session);
                if reply.result.get(ACCOUNT_REFUSED) == Some(&Value::Bool(true))
                    && let Some(line) = line
                {
                    self.refusals.note(line.account_key());
                }
            }
            Ok(reply)
        })
    }
}

impl<B: Send + Sync + 'static, E: Send + Sync + 'static> ActorRuntimeHost<B, E> {
    /// Take the place of a prompt among all that are being sent, then offer it.
    async fn offer(
        self: Arc<Self>,
        effect: ScheduledEffect,
        offer: Offer,
        places: Arc<Semaphore>,
    ) -> Option<Duration> {
        let mut shutdown = offer.shutdown.clone();
        // Without a place nothing is claimed, so the prompt is still certainly
        // unsent when the process stops here.
        let place = places.acquire_owned();
        tokio::pin!(place);
        let place = loop {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => return None,
                // Never closed.
                place = &mut place => break place.ok()?,
                () = tokio::time::sleep(LOOK_AGAIN), if !offer.stale => {
                    // It stays the first of its account.
                    let _ = offer.handler.may_leave(&effect.actor, &effect.attempt.effect_id);
                }
            }
        };
        *offer.place.lock() = Some(place);
        self.try_effect(effect, Arc::new(offer)).await
    }

    /// Let prompts that began to leave end with their real outcome. What takes
    /// longer than [`STOP_WAIT`] is cut and stays uncertain, as after a crash.
    async fn finish_prompts(mut running: JoinSet<Option<Duration>>) {
        let ended = async { while running.join_next().await.is_some() {} };
        if tokio::time::timeout(STOP_WAIT, ended).await.is_err() {
            let cut = running.len();
            tracing::warn!(cut, "session prompts did not end before the stop");
            running.shutdown().await;
        }
    }

    /// Offer prompts until `shutdown`, then finish those that began.
    pub(super) async fn run_sessions(
        self: Arc<Self>,
        handlers: EffectHandlers,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let Some(places) = handlers.places() else {
            return;
        };
        let refusals = Arc::<Refusals>::default();
        let mut committed = self.ledger.committed();
        let mut running = JoinSet::new();
        // The actor, the effect and its account's queue by the task that offers it.
        let mut active = BTreeMap::new();
        // Until everything from before this process went back.
        let mut earlier = true;
        let mut batch = BATCH;
        loop {
            committed.borrow_and_update();
            let mut wait = POLL;
            match self.due_effects(&handlers, Lane::Sessions, batch).await {
                Ok(due) => {
                    if earlier && due.is_empty() && running.is_empty() {
                        earlier = false;
                    }
                    let (more, before) = (due.len() == batch, active.len());
                    let mut waiting = BTreeSet::new();
                    for effect in due {
                        let Some(handler) = handlers.get(&effect.component, &effect.kind) else {
                            continue;
                        };
                        let queue = handler.queue(&effect.actor);
                        let stale = earlier || effect.attempts > 0;
                        // Each one has its place from now on, in this order. The
                        // handler asks once more when the prompt leaves.
                        // Only the first of a session has one.
                        if waiting.contains(&effect.actor)
                            || active.values().any(|(actor, _, _)| *actor == effect.actor)
                        {
                            continue;
                        }
                        let id = &effect.attempt.effect_id;
                        if queue.is_some() && !stale && !handler.may_leave(&effect.actor, id) {
                            waiting.insert(effect.actor);
                            continue;
                        }
                        if queue.is_some() && active.values().any(|(_, _, other)| *other == queue) {
                            waiting.insert(effect.actor);
                            continue;
                        }
                        let offer = Offer {
                            handler,
                            refusals: Arc::clone(&refusals),
                            stale,
                            shutdown: shutdown.clone(),
                            place: Mutex::new(None),
                        };
                        let who = (
                            effect.actor.clone(),
                            effect.attempt.effect_id.clone(),
                            queue,
                        );
                        let task = self.clone().offer(effect, offer, Arc::clone(&places));
                        active.insert(running.spawn(task).id(), who);
                    }
                    if more && active.len() == before {
                        batch = batch.saturating_mul(2);
                        continue;
                    }
                    batch = BATCH;
                    if !waiting.is_empty() {
                        wait = LOOK_AGAIN;
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "session prompt scheduling failed");
                    wait = IDLE;
                }
            }
            let mut failed = None;
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => break,
                Some(done) = running.join_next_with_id() => match done {
                    Ok((task, _)) => drop(active.remove(&task)),
                    Err(error) => {
                        failed = active.remove(&error.id()).map(|(_, effect, _)| (effect, error));
                    }
                },
                _ = committed.changed() => {}
                () = tokio::time::sleep(wait) => {}
            }
            if let Some((effect, error)) = failed {
                self.panicked(effect, &error).await;
            }
        }
        Self::finish_prompts(running).await;
    }
}
