//! Actor access for the Controller itself, with the authority of loopback.
use super::*;
use crate::{actor_ledger::Receipt, actor_runtime::EffectHandlers};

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
        self.commit_local(None, actor, op_id, input, TransitionPriority::Background)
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
        let foreground = TransitionPriority::Foreground;
        self.commit_local(Some(component), actor, op_id, input, foreground)
            .await
    }

    async fn commit_local(
        &self,
        component: Option<&str>,
        actor: &str,
        op_id: &str,
        input: Value,
        priority: TransitionPriority,
    ) -> anyhow::Result<Receipt> {
        let (service, scope) = self.local().await;
        let epoch = {
            let service = service.clone();
            tokio::task::spawn_blocking(move || {
                let now = || chrono::Utc::now().timestamp_millis();
                service
                    .diagnostics(AdmissionOrigin::LocalLoopback, &now)?
                    .ok_or(AdmissionError::NotSessionHome)
                    .map(|d| d.epoch)
            })
            .await??
        };
        service
            .run_turn(&Turn {
                actor,
                component,
                delivery: None,
                owner_scope: &scope,
                op_id,
                origin: AdmissionOrigin::LocalLoopback,
                home_epoch: epoch,
                created_at_ms: chrono::Utc::now().timestamp_millis(),
                priority,
                input,
            })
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
        tokio::spawn(service.run_effects(handlers, shutdown));
    }

    async fn local(&self) -> (Arc<dyn backend::HomeAdmissionBackend>, String) {
        let home = self.home.lock().await;
        (home.service.clone(), home.home_id.clone())
    }
}
