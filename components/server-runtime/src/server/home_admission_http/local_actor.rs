//! Actor access for the Controller itself, with the authority of loopback.
use super::*;
use crate::{
    actor_ledger::{Ledger, Receipt, Source},
    actor_runtime::{CoreRows, EffectHandlers, STOP_WAIT, TurnOutcome},
};

/// The task that runs the effects, and the signal that ends it.
pub(super) type Effects = (
    tokio::task::JoinHandle<()>,
    tokio::sync::watch::Receiver<bool>,
);

impl HomeAdmissionHttpService {
    /// The first component whose Packs this Home deploys, if it runs any.
    pub async fn pack_component(&self) -> Option<String> {
        let home = self.home.lock().await;
        Some(home.deployers.first()?.component_id().to_owned())
    }

    /// Whether this Home is configured to run `component`.
    pub async fn runs_component(&self, component: &str) -> bool {
        let home = self.home.lock().await;
        home.deployers
            .iter()
            .any(|deployer| deployer.component_id() == component)
    }

    /// Commit one background turn of `actor` in the first component.
    pub async fn local_turn(&self, actor: &str, op_id: &str, input: Value) -> anyhow::Result<()> {
        let background = TransitionPriority::Background;
        self.commit_local(None, actor, op_id, input, background, None)
            .await
            .map(|_| ())
    }

    /// Commit one turn of `actor` in `component`.
    pub async fn component_turn(
        &self,
        component: &str,
        actor: &str,
        op_id: &str,
        input: Value,
    ) -> anyhow::Result<Receipt> {
        self.component_turn_with(component, actor, op_id, input, None)
            .await
    }

    /// Commit one turn of `actor`, and `rows` of Core in the same commit. A
    /// repeated `op_id` writes neither again.
    pub async fn component_turn_with(
        &self,
        component: &str,
        actor: &str,
        op_id: &str,
        input: Value,
        rows: Option<CoreRows>,
    ) -> anyhow::Result<Receipt> {
        let foreground = TransitionPriority::Foreground;
        let committed = self.commit_local(Some(component), actor, op_id, input, foreground, rows);
        Ok(committed.await?.receipt)
    }

    /// Give a Rust actor one command of a user and return its answer.
    pub async fn command(
        &self,
        component: &str,
        actor: &str,
        op_id: &str,
        command: Value,
    ) -> anyhow::Result<TurnOutcome> {
        let foreground = TransitionPriority::Foreground;
        self.commit_local(Some(component), actor, op_id, command, foreground, None)
            .await
    }

    /// Where Core keeps its own rows beside the actors, if this Home has any.
    pub async fn ledger(&self) -> Option<Ledger> {
        self.local().await.0.ledger()
    }

    async fn commit_local(
        &self,
        component: Option<&str>,
        actor: &str,
        op_id: &str,
        input: Value,
        priority: TransitionPriority,
        rows: Option<CoreRows>,
    ) -> anyhow::Result<TurnOutcome> {
        let (service, scope) = self.local().await;
        let epoch = service
            .ledger()
            .ok_or(AdmissionError::NotSessionHome)?
            .epoch();
        service
            .run_turn(
                &Turn {
                    actor,
                    component,
                    delivery: None,
                    source: Source::Host,
                    owner_scope: &scope,
                    op_id,
                    origin: AdmissionOrigin::LocalLoopback,
                    home_epoch: epoch,
                    created_at_ms: chrono::Utc::now().timestamp_millis(),
                    priority,
                    input,
                },
                rows,
            )
            .await
    }

    pub async fn local_state(&self, actor: &str) -> anyhow::Result<Option<Value>> {
        let (service, scope) = self.local().await;
        let actor = actor.to_owned();
        tokio::task::spawn_blocking(move || service.actor_state(&actor, &scope)).await?
    }

    /// Deliver committed messages, due wakes and effect results until
    /// `shutdown`, and run the effects `handlers` accepts. Call once.
    pub async fn start_actors(
        &self,
        handlers: EffectHandlers,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) {
        let (service, _) = self.local().await;
        tokio::spawn(service.run_driver(shutdown.clone()));
        let effects = tokio::spawn(service.run_effects(handlers, shutdown.clone()));
        *self.effects.lock() = Some((effects, shutdown));
    }

    /// Wait for effects that an orderly stop lets finish, so that the ledger
    /// still takes their outcome: those of Packs and the prompts of sessions.
    /// The scheduler limits both together to [`STOP_WAIT`]; the second more is
    /// for a ledger that does not answer. Without the signal they do not end,
    /// so nothing waits.
    pub(super) async fn effects_ended(&self) {
        let effects = self.effects.lock().take();
        if let Some((mut task, stop)) = effects
            && *stop.borrow()
        {
            let bound = STOP_WAIT + std::time::Duration::from_secs(1);
            match tokio::time::timeout(bound, &mut task).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::error!(%error, "the effect scheduler failed"),
                Err(error) => {
                    tracing::warn!(%error, "the effect scheduler did not end in time");
                    task.abort();
                }
            }
        }
    }

    async fn local(&self) -> (Arc<dyn backend::HomeAdmissionBackend>, String) {
        let home = self.home.lock().await;
        (home.service.clone(), home.home_id.clone())
    }
}
