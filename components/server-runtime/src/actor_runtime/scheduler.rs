//! Runs the effects that Packs commit, for the kinds the host registered
//! (K2). The ledger commits MayHaveSent before a handler is called. After an
//! uncertain send, Class 1 repeats, Class 2 asks the handler what happened
//! and Class 3 stops for good and tells its actor the outcome is unknown.
//!
//! The Pack picks the class, so the host decides separately which kinds may
//! prompt an agent. Those must be Class 3, and they run one at a time and
//! spaced out, so that no fault or restart repeats or bunches prompts. Only the
//! prompts of sessions have a lane of their own (`session_lane`).
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    task::{AbortHandle, Id, JoinSet, spawn_blocking},
    time::Instant,
};

use super::{
    ActorRuntimeHost, DispatchReceipt, RetryProof,
    driver::{IDLE, backoff_ms},
    effects::Sent,
    now_ms,
    session_lane::{Line, STOP_WAIT},
};
use crate::actor_ledger::{
    Authority, EffectClass, EffectOutcome, ExecutionState, HomeWriter, LedgerReads,
    ScheduledEffect, WriteClass,
};

const CONCURRENCY: usize = 8;
/// Waiting prompts asked for readiness in one pass.
const READINESS_CHECKS: usize = 16;
/// A handler that runs longer is treated as an uncertain send.
const DEADLINE: Duration = Duration::from_secs(300);

/// Least time from startup, or from the end of a prompt's dispatch, to the
/// next prompt.
pub(super) const PROMPT_SPACING: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(30)
};

/// How long an orderly stop waits for handlers that `finish`. The host kills
/// the process 30 seconds after the signal, and the last transcripts are stored
/// later than this. That gets 12 of them, and returning prompts comes before.
const DRAIN: Duration = if cfg!(test) {
    Duration::from_secs(10)
} else {
    STOP_WAIT
};

/// Finds retries that were scheduled before this process started.
pub(super) const POLL: Duration = Duration::from_secs(5);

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

    /// Only for session prompts: like `dispatch`, but the handler gives `place`
    /// back as soon as the Hub's dispatcher would.
    fn dispatch_from(
        &self,
        request: EffectRequest,
        place: OwnedSemaphorePermit,
    ) -> BoxFuture<'_, Result<EffectReply>> {
        let reply = self.dispatch(request);
        Box::pin(async move {
            let _place = place;
            reply.await
        })
    }

    /// Whether a prompt could go out now. While it cannot, the effect waits
    /// unsent and gives up its place to the next prompt.
    fn ready(&self, _: EffectRequest) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async { Ok(true) })
    }

    /// Whether a dispatch can prompt an agent. Say no only if it never does.
    fn sends_prompt(&self) -> bool {
        true
    }

    /// Only for a host's own handler of session prompts: they leave through
    /// `session_lane` and count towards this limit, which the Hub's dispatcher
    /// uses as well.
    fn session_places(&self) -> Option<Arc<Semaphore>> {
        None
    }

    /// Whose session it is. The session lane sends nothing without it.
    fn line(&self, _: &EffectRequest) -> Option<Line> {
        None
    }

    /// The queue of its account, if the prompts of all its sessions leave one at a
    /// time.
    fn queue(&self, _actor: &str) -> Option<String> {
        None
    }

    /// Whether that queue lets the prompt `_effect` leave now. If not, asking keeps its
    /// place.
    fn may_leave(&self, _actor: &str, _effect: &str) -> bool {
        true
    }

    /// Whether an orderly stop waits a few seconds for a running dispatch
    /// instead of cutting it off. Never asked of a handler that can prompt.
    fn finishes(&self) -> bool {
        false
    }

    /// Class 2 only: what became of an earlier dispatch.
    fn reconcile(&self, _: EffectRequest) -> BoxFuture<'_, Result<Reconciled>> {
        Box::pin(async { Ok(Reconciled::Unknown) })
    }
}

/// Which effects leave together.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane {
    /// They prompt nobody.
    Free,
    /// One at a time, spaced out.
    Prompts,
    Sessions,
}

impl Lane {
    fn of(handler: &dyn EffectHandler) -> Self {
        if handler.session_places().is_some() {
            Self::Sessions
        } else if handler.sends_prompt() {
            Self::Prompts
        } else {
            Self::Free
        }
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

    pub fn extend(&mut self, other: Self) {
        self.0.extend(other.0);
    }

    fn keys(&self, lane: Lane) -> Vec<(&str, &str)> {
        self.0
            .iter()
            .filter(|(_, handler)| Lane::of(handler.as_ref()) == lane)
            .map(|((component, kind), _)| (component.as_str(), kind.as_str()))
            .collect()
    }

    pub(super) fn places(&self) -> Option<Arc<Semaphore>> {
        self.0.values().find_map(|handler| handler.session_places())
    }

    pub(super) fn get(&self, component: &str, kind: &str) -> Option<Arc<dyn EffectHandler>> {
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
    pub(super) async fn try_effect(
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
            let saved = self.effect_failed(id, due, error.to_string()).await;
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

    /// Look at the effect again at `due_at_ms`.
    async fn effect_failed(&self, id: String, due_at_ms: i64, error: String) -> Result<()> {
        self.ledger
            .write_async(WriteClass::Control, move |home| {
                home.effect_failed(&id, due_at_ms, &error)
            })
            .await
    }

    /// The unwinding task fenced its effect. Back off before the next try.
    pub(super) async fn panicked(&self, id: String, error: &tokio::task::JoinError) {
        tracing::error!(effect_id = id, %error, "Actor effect task failed");
        let due = now_ms() + i64::try_from(IDLE.as_millis()).unwrap_or(i64::MAX);
        if self
            .effect_failed(id, due, error.to_string())
            .await
            .is_err()
        {
            tracing::error!("could not record an effect's retry");
        }
    }

    pub(super) async fn due_effects(
        &self,
        handlers: &EffectHandlers,
        lane: Lane,
        limit: usize,
    ) -> Result<Vec<ScheduledEffect>> {
        let (ledger, handlers) = (self.ledger.clone(), handlers.clone());
        spawn_blocking(move || {
            ledger.read(|db| db.due_effects(&handlers.keys(lane), now_ms(), limit))
        })
        .await?
    }

    /// The next prompt that can go out. The others are looked at again later.
    async fn next_prompt(
        self: &Arc<Self>,
        handlers: &EffectHandlers,
        waited: &mut BTreeMap<String, i64>,
    ) -> Result<Option<ScheduledEffect>> {
        for effect in self
            .due_effects(handlers, Lane::Prompts, READINESS_CHECKS)
            .await?
        {
            // These are only reported or refused, not sent.
            if effect.sent
                || effect.execution == ExecutionState::Abandoned
                || effect.class != EffectClass::Unverifiable
            {
                return Ok(Some(effect));
            }
            let Some(handler) = handlers.get(&effect.component, &effect.kind) else {
                continue;
            };
            let (host, observed) = (self.clone(), effect.clone());
            let ready = async {
                let request = spawn_blocking(move || host.request(&observed)).await??;
                // In a task of its own, so that a panic stays there.
                tokio::spawn(
                    async move { tokio::time::timeout(POLL, handler.ready(request)).await? },
                )
                .await?
            };
            let waits = match ready.await {
                Ok(true) => {
                    waited.remove(&effect.attempt.effect_id);
                    return Ok(Some(effect));
                }
                Ok(false) => {
                    // Something holds it that ends by itself or by a person.
                    let id = effect.attempt.effect_id;
                    let times = waited.entry(id.clone()).or_default();
                    let due = now_ms() + backoff_ms(*times);
                    *times += 1;
                    let wait =
                        move |home: &mut HomeWriter| home.effect_waits(&id, due, "not ready");
                    self.ledger.write_async(WriteClass::Control, wait).await?;
                    continue;
                }
                Err(error) => error.to_string(),
            };
            let due = now_ms() + backoff_ms(effect.attempts);
            self.effect_failed(effect.attempt.effect_id, due, waits)
                .await?;
        }
        Ok(None)
    }

    /// Run until `shutdown`, and then until handlers that `finish` are done.
    /// Dropping any other running handler records its effect as an uncertain
    /// send, as a crash would. Prompts of sessions that began get the same
    /// bounded time to end first.
    pub(crate) async fn run_effects(
        self: Arc<Self>,
        handlers: EffectHandlers,
        shutdown: watch::Receiver<bool>,
    ) {
        let sessions = self
            .clone()
            .run_sessions(handlers.clone(), shutdown.clone());
        tokio::join!(self.run_packs(handlers, shutdown), sessions);
    }

    async fn run_packs(
        self: Arc<Self>,
        handlers: EffectHandlers,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let mut committed = self.ledger.committed();
        let mut running = JoinSet::new();
        // Effect IDs by the task that runs them.
        let mut active = BTreeMap::new();
        // Tasks that a stop cuts off at once.
        let mut unfinished: BTreeMap<Id, AbortHandle> = BTreeMap::new();
        let mut prompting: Option<Id> = None;
        // How often each prompt was not ready. A new process asks sooner again.
        let mut waited = BTreeMap::new();
        let mut prompt_at = Instant::now() + PROMPT_SPACING;
        let mut retry_at = Instant::now() + POLL;
        loop {
            committed.borrow_and_update();
            let mut due = self
                .due_effects(&handlers, Lane::Free, CONCURRENCY * 2)
                .await;
            if prompting.is_none() && Instant::now() >= prompt_at {
                due = match (self.next_prompt(&handlers, &mut waited).await, due) {
                    (Ok(prompt), Ok(others)) => Ok(prompt.into_iter().chain(others).collect()),
                    (Err(error), _) | (_, Err(error)) => Err(error),
                };
            }
            match due {
                Ok(due) => {
                    for effect in due {
                        let id = effect.attempt.effect_id.clone();
                        if running.len() >= CONCURRENCY || active.values().any(|other| *other == id)
                        {
                            continue;
                        }
                        let Some(handler) = handlers.get(&effect.component, &effect.kind) else {
                            continue;
                        };
                        let prompt = handler.sends_prompt();
                        let finishes = handler.finishes() && !prompt;
                        let abort = running.spawn(self.clone().try_effect(effect, handler));
                        let task = abort.id();
                        if !finishes {
                            unfinished.insert(task, abort);
                        }
                        active.insert(task, id);
                        if prompt {
                            prompting = Some(task);
                        }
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
            let mut failed = None;
            tokio::select! {
                biased;
                // Without the guard that `wait_for` returns.
                () = async { drop(shutdown.wait_for(|stop| *stop).await) } => {
                    unfinished.values().for_each(AbortHandle::abort);
                    // Nothing new starts. What is late is cut off after all.
                    let drained = async { while running.join_next().await.is_some() {} };
                    if tokio::time::timeout(DRAIN, drained).await.is_err() {
                        tracing::warn!("a stop cut off effects that did not finish in time");
                    }
                    // They hold the ledger until they are gone.
                    running.shutdown().await;
                    return;
                }
                Some(done) = running.join_next_with_id() => {
                    // A panic releases its own task only: a prompt can still
                    // be running beside it.
                    let task = match &done {
                        Ok((task, _)) => *task,
                        Err(error) => error.id(),
                    };
                    unfinished.remove(&task);
                    let effect = active.remove(&task);
                    if prompting.take_if(|prompt| *prompt == task).is_some() {
                        prompt_at = Instant::now() + PROMPT_SPACING;
                    }
                    let again = match (done, effect) {
                        (Ok((_, again)), _) => again,
                        (Err(error), effect) => {
                            failed = effect.map(|effect| (effect, error));
                            None
                        }
                    };
                    if let Some(delay) = again {
                        retry_at = retry_at.min(Instant::now() + delay);
                    }
                },
                _ = committed.changed() => {}
                () = tokio::time::sleep_until(retry_at) => {
                    retry_at = Instant::now() + POLL;
                }
            }
            if let Some((effect, error)) = failed {
                self.panicked(effect, &error).await;
            }
        }
    }
}
