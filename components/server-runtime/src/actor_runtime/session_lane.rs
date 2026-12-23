//! The lane for the prompts of sessions. Packs' prompts leave one at a time
//! with a pause between them. A session's prompt already passed its queue, and
//! its handler asks the same gates as the Hub's dispatcher, so here at most one
//! leaves per session, and the Hub and the lane share one limit.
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
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};

use anyhow::Result;
use futures::future::BoxFuture;
use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::{
    sync::{Semaphore, watch},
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

/// Prompts read from the ledger at once.
const BATCH: usize = 64;

/// Least time from a refusal to the next offer, for the session and, when the
/// account refused, for all its sessions. It is the pace at which session
/// maintenance retries, so no wake of the queue can be faster.
pub(super) const AGAIN: Duration = Duration::from_secs(2);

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

fn refused(reason: &str) -> EffectReply {
    EffectReply {
        outcome: EffectOutcome::NotApplied,
        actual_minor: 0,
        result: json!({"reason": reason}),
    }
}

/// The handler of one effect as the lane lets it act.
struct Offer {
    handler: Arc<dyn EffectHandler>,
    refusals: Arc<Refusals>,
    /// Not offered by this decision of the session.
    stale: bool,
}

impl Offer {
    /// Why the handler is not even asked.
    fn stays(&self, session: &str, line: Option<&Line>) -> Option<&'static str> {
        let Some(line) = line else {
            return Some("the session is not known");
        };
        if EgressVendor::from_provider(&line.provider) == EgressVendor::Anthropic {
            return Some("prompts to Anthropic do not leave through the session actor yet");
        }
        if self.stale {
            return Some("the prompt was not sent when it was decided");
        }
        (self.refusals.recent(session) || self.refusals.recent(&line.account_key()))
            .then_some("refused a moment ago")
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
            if let Some(reason) = self.stays(&session, line.as_ref()) {
                return Ok(refused(reason));
            }
            let reply = self.handler.dispatch(request).await?;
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
        // Never closed. Without a place nothing is claimed, so the prompt is
        // still certainly unsent when the process stops here.
        let _place = places.acquire_owned().await.ok()?;
        self.try_effect(effect, Arc::new(offer)).await
    }

    /// Run until `shutdown`, like [`Self::run_effects`].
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
        // The actor and the effect by the task that offers it.
        let mut active = BTreeMap::new();
        // Until everything from before this process went back.
        let mut earlier = true;
        loop {
            committed.borrow_and_update();
            let mut wait = POLL;
            match self.due_effects(&handlers, Lane::Sessions, BATCH).await {
                Ok(due) => {
                    if earlier && due.is_empty() && running.is_empty() {
                        earlier = false;
                    }
                    for effect in due {
                        if active.values().any(|(actor, _)| *actor == effect.actor) {
                            continue;
                        }
                        let Some(handler) = handlers.get(&effect.component, &effect.kind) else {
                            continue;
                        };
                        let offer = Offer {
                            handler,
                            refusals: Arc::clone(&refusals),
                            stale: earlier || effect.attempts > 0,
                        };
                        let who = (effect.actor.clone(), effect.attempt.effect_id.clone());
                        let task = self.clone().offer(effect, offer, Arc::clone(&places));
                        active.insert(running.spawn(task).id(), who);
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
                _ = shutdown.wait_for(|stop| *stop) => return,
                Some(done) = running.join_next_with_id() => match done {
                    Ok((task, _)) => drop(active.remove(&task)),
                    Err(error) => {
                        failed = active.remove(&error.id()).map(|(_, effect)| (effect, error));
                    }
                },
                _ = committed.changed() => {}
                () = tokio::time::sleep(wait) => {}
            }
            if let Some((effect, error)) = failed {
                self.panicked(effect, &error).await;
            }
        }
    }
}
