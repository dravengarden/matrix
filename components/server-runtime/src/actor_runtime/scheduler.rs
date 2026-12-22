//! Runs the effects that Packs commit, for the kinds the host registered
//! (K2). The ledger commits MayHaveSent before a handler is called. After an
//! uncertain send, Class 1 repeats, Class 2 asks the handler what happened
//! and Class 3 stops for good and tells its actor the outcome is unknown.
//!
//! The Pack picks the class, so the host decides separately which kinds may
//! prompt an agent. Those must be Class 3, and they run one at a time and
//! spaced out, so that no fault or restart repeats or bunches prompts.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::{
    sync::watch,
    task::{JoinSet, spawn_blocking},
    time::Instant,
};

use super::{
    ActorRuntimeHost, DispatchReceipt, RetryProof,
    driver::{IDLE, backoff_ms},
    effects::Sent,
    now_ms,
};
use crate::actor_ledger::{
    Authority, EffectClass, EffectOutcome, ExecutionState, LedgerReads, ScheduledEffect, WriteClass,
};

const CONCURRENCY: usize = 8;
/// A handler that runs longer is treated as an uncertain send.
const DEADLINE: Duration = Duration::from_secs(300);

/// Least time from startup, or from the end of a prompt's dispatch, to the
/// next prompt.
pub(super) const PROMPT_SPACING: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(30)
};

/// Finds retries that were scheduled before this process started.
const POLL: Duration = Duration::from_secs(5);

/// What a handler acts on. `effect_id` is the idempotency key.
#[derive(Clone, Debug)]
pub struct EffectRequest {
    pub effect_id: String,
    pub actor: String,
    pub owner_scope: String,
    pub attempt_generation: i64,
    pub payload: Value,
}

/// A conclusive outcome. `result` goes to the actor.
#[derive(Debug)]
pub struct EffectReply {
    pub outcome: EffectOutcome,
    pub actual_minor: i64,
    pub result: Value,
}

pub enum Reconciled {
    Settled(EffectReply),
    /// Authoritative evidence that the effect did not happen.
    NotApplied,
    Unknown,
}

/// Performs one effect kind under the host's own checks. An error means the
/// outcome is uncertain; report a refusal as `NotApplied`.
pub trait EffectHandler: Send + Sync + 'static {
    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>>;

    /// Whether a dispatch can prompt an agent. Say no only if it never does.
    fn sends_prompt(&self) -> bool {
        true
    }

    /// Class 2 only: what became of an earlier dispatch.
    fn reconcile(&self, _: EffectRequest) -> BoxFuture<'_, Result<Reconciled>> {
        Box::pin(async { Ok(Reconciled::Unknown) })
    }
}

/// Handlers by the component that may use them and the `kind` in the
/// effect's payload. An effect of any other kind is never dispatched.
#[derive(Clone, Default)]
pub struct EffectHandlers(BTreeMap<(String, String), Arc<dyn EffectHandler>>);

impl EffectHandlers {
    pub fn with(mut self, component: &str, kind: &str, handler: impl EffectHandler) -> Self {
        self.0
            .insert((component.into(), kind.into()), Arc::new(handler));
        self
    }

    fn keys(&self, prompts: bool) -> Vec<(&str, &str)> {
        self.0
            .iter()
            .filter(|(_, handler)| handler.sends_prompt() == prompts)
            .map(|((component, kind), _)| (component.as_str(), kind.as_str()))
            .collect()
    }

    fn get(&self, component: &str, kind: &str) -> Option<Arc<dyn EffectHandler>> {
        self.0.get(&(component.into(), kind.into())).cloned()
    }
}

fn authority(scope: &str) -> Authority<'_> {
    Authority {
        owner_scope: scope,
        device: "matrix.local-loopback",
        generation: 1,
    }
}

fn report(effect: &ScheduledEffect, outcome: EffectOutcome, result: &Value) -> Result<Vec<u8>> {
    let outcome = match outcome {
        EffectOutcome::Applied => "applied",
        EffectOutcome::NotApplied => "not_applied",
        EffectOutcome::PartiallyApplied => "partially_applied",
        EffectOutcome::Unknown | EffectOutcome::NotSent => "unknown",
    };
    Ok(serde_json::to_vec(&json!({
        "effectId": effect.attempt.effect_id, "kind": effect.kind,
        "outcome": outcome, "result": result,
    }))?)
}

fn receipt(reply: &EffectReply) -> DispatchReceipt {
    DispatchReceipt {
        outcome: reply.outcome,
        actual_minor: reply.actual_minor,
    }
}

impl<B: Send + Sync + 'static, E: Send + Sync + 'static> ActorRuntimeHost<B, E> {
    fn request(&self, effect: &ScheduledEffect) -> Result<EffectRequest> {
        let stored = self.effect(authority(&effect.owner_scope), &effect.attempt.effect_id)?;
        Ok(EffectRequest {
            effect_id: effect.attempt.effect_id.clone(),
            actor: effect.actor.clone(),
            owner_scope: effect.owner_scope.clone(),
            attempt_generation: stored.attempt.attempt_generation,
            payload: serde_json::from_slice(&stored.payload)?,
        })
    }

    /// True once a new dispatch is allowed, false if the effect settled.
    async fn reconcile(
        self: &Arc<Self>,
        effect: &ScheduledEffect,
        handler: &Arc<dyn EffectHandler>,
    ) -> Result<bool> {
        let proof = if effect.class == EffectClass::Idempotent {
            RetryProof::Idempotent
        } else {
            let (host, observed) = (self.clone(), effect.clone());
            let request = spawn_blocking(move || host.request(&observed)).await??;
            match tokio::time::timeout(DEADLINE, handler.reconcile(request)).await?? {
                Reconciled::Unknown => anyhow::bail!("effect outcome still unknown"),
                Reconciled::NotApplied => RetryProof::NotApplied,
                Reconciled::Settled(reply) => {
                    let (host, effect) = (self.clone(), effect.clone());
                    spawn_blocking(move || {
                        super::envelope::amount(reply.actual_minor)?;
                        let report = report(&effect, reply.outcome, &reply.result)?;
                        host.ledger.write(WriteClass::Control, move |home| {
                            home.reconcile_with_report(
                                &effect.attempt,
                                reply.outcome,
                                reply.actual_minor,
                                &report,
                            )
                        })
                    })
                    .await??;
                    return Ok(false);
                }
            }
        };
        let (host, effect) = (self.clone(), effect.clone());
        spawn_blocking(move || {
            host.reconcile_retry(authority(&effect.owner_scope), &effect.attempt, proof)
        })
        .await??;
        Ok(true)
    }

    async fn run_effect(
        self: &Arc<Self>,
        effect: &ScheduledEffect,
        handler: &Arc<dyn EffectHandler>,
    ) -> Result<()> {
        if effect.execution == ExecutionState::Abandoned {
            tracing::error!(
                effect_id = effect.attempt.effect_id,
                kind = effect.kind,
                actor = effect.actor,
                "Stopped an effect whose outcome is unknown"
            );
            let (host, effect) = (self.clone(), effect.clone());
            return spawn_blocking(move || {
                let report = report(&effect, EffectOutcome::Unknown, &Value::Null)?;
                host.ledger.write(WriteClass::Control, move |home| {
                    home.report_abandoned(&effect.attempt, &report)
                })
            })
            .await?;
        }
        let forbidden = handler.sends_prompt() && effect.class != EffectClass::Unverifiable;
        ensure!(
            !(forbidden && effect.sent),
            "never repeat an uncertain prompt"
        );
        if effect.sent && effect.execution == ExecutionState::WorkerLost {
            ensure!(
                effect.class != EffectClass::Unverifiable,
                "never repeat an uncertain Class 3 send"
            );
            if !self.reconcile(effect, handler).await? {
                return Ok(());
            }
        }
        let auth = authority(&effect.owner_scope);
        self.dispatch_reported(auth, &effect.attempt, |claimed| async move {
            let request = EffectRequest {
                effect_id: effect.attempt.effect_id.clone(),
                actor: effect.actor.clone(),
                owner_scope: effect.owner_scope.clone(),
                attempt_generation: claimed.attempt.attempt_generation,
                payload: serde_json::from_slice(&claimed.payload)?,
            };
            let reply = if forbidden {
                EffectReply {
                    outcome: EffectOutcome::NotApplied,
                    actual_minor: 0,
                    result: json!({"error": "an effect that sends a prompt must be unverifiable"}),
                }
            } else {
                tokio::time::timeout(DEADLINE, handler.dispatch(request))
                    .await
                    .context("effect handler timed out")??
            };
            Ok(Sent {
                receipt: receipt(&reply),
                report: Some(report(effect, reply.outcome, &reply.result)?),
            })
        })
        .await?;
        Ok(())
    }

    /// Returns when to look at the effect again if it did not settle.
    async fn try_effect(
        self: Arc<Self>,
        effect: ScheduledEffect,
        handler: Arc<dyn EffectHandler>,
    ) -> Option<Duration> {
        let id = effect.attempt.effect_id.clone();
        let mut again = None;
        if let Err(error) = self.run_effect(&effect, &handler).await {
            tracing::warn!(effect_id = id, kind = effect.kind, %error, "Actor effect not settled");
            let delay = backoff_ms(effect.attempts);
            again = Some(Duration::from_millis(delay.unsigned_abs()));
            let due = now_ms() + delay;
            let error = error.to_string();
            let saved = self
                .ledger
                .write_async(WriteClass::Control, move |home| {
                    home.effect_failed(&id, due, &error)
                })
                .await;
            if saved.is_err() {
                tracing::error!("could not record an effect's retry");
                // Do not spin on an effect the ledger still calls due.
                tokio::time::sleep(IDLE).await;
            }
        }
        // A report may have been queued, or a slot freed.
        self.ledger.wake();
        again
    }

    async fn due_effects(
        &self,
        handlers: &EffectHandlers,
        prompts: bool,
        limit: usize,
    ) -> Result<Vec<ScheduledEffect>> {
        let (ledger, handlers) = (self.ledger.clone(), handlers.clone());
        spawn_blocking(move || {
            ledger.read(|db| db.due_effects(&handlers.keys(prompts), now_ms(), limit))
        })
        .await?
    }

    /// Run until `shutdown`. Dropping a running handler records its effect as
    /// an uncertain send, as a crash would.
    pub(crate) async fn run_effects(
        self: Arc<Self>,
        handlers: EffectHandlers,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let mut committed = self.ledger.committed();
        let mut running = JoinSet::new();
        let mut active = BTreeSet::new();
        let mut prompting: Option<String> = None;
        let mut prompt_at = Instant::now() + PROMPT_SPACING;
        let mut retry_at = Instant::now() + POLL;
        loop {
            committed.borrow_and_update();
            let mut due = self.due_effects(&handlers, false, CONCURRENCY * 2).await;
            if prompting.is_none() && Instant::now() >= prompt_at {
                due = match (self.due_effects(&handlers, true, 1).await, due) {
                    (Ok(mut prompt), Ok(others)) => {
                        prompt.extend(others);
                        Ok(prompt)
                    }
                    (Err(error), _) | (_, Err(error)) => Err(error),
                };
            }
            match due {
                Ok(due) => {
                    for effect in due {
                        let id = effect.attempt.effect_id.clone();
                        if running.len() >= CONCURRENCY || active.contains(&id) {
                            continue;
                        }
                        let Some(handler) = handlers.get(&effect.component, &effect.kind) else {
                            continue;
                        };
                        if handler.sends_prompt() {
                            prompting = Some(id.clone());
                        }
                        active.insert(id.clone());
                        let task = self.clone().try_effect(effect, handler);
                        running.spawn(async move { (id, task.await) });
                    }
                }
                Err(error) => {
                    tracing::error!(%error, "Actor effect scheduling failed");
                    retry_at = Instant::now() + IDLE;
                }
            }
            if prompting.is_none() && prompt_at > Instant::now() {
                retry_at = retry_at.min(prompt_at);
            }
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => return,
                Some(done) = running.join_next() => match done {
                    Ok((id, again)) => {
                        active.remove(&id);
                        if prompting.take_if(|prompt| *prompt == id).is_some() {
                            prompt_at = Instant::now() + PROMPT_SPACING;
                        }
                        if let Some(delay) = again {
                            retry_at = retry_at.min(Instant::now() + delay);
                        }
                    }
                    Err(error) => {
                        // The panicking task's ID is unknown. Its effect was
                        // fenced on unwind, so forget only finished ones.
                        tracing::error!(%error, "Actor effect task failed");
                        active.clear();
                        prompting = None;
                        prompt_at = Instant::now() + PROMPT_SPACING;
                    }
                },
                _ = committed.changed() => {}
                () = tokio::time::sleep_until(retry_at) => {
                    retry_at = Instant::now() + POLL;
                }
            }
        }
    }
}
