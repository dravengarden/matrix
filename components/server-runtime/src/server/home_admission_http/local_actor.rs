//! Actor access for the Controller itself, with the authority of loopback.
use super::*;

impl HomeAdmissionHttpService {
    /// The component whose Packs this Home deploys, if it runs any.
    pub async fn pack_component(&self) -> Option<String> {
        let home = self.home.lock().await;
        Some(home.deployer.as_ref()?.component_id().to_owned())
    }

    /// Commit one background turn of `actor`.
    pub async fn local_turn(&self, actor: &str, op_id: &str, input: Value) -> anyhow::Result<()> {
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
                owner_scope: &scope,
                op_id,
                origin: AdmissionOrigin::LocalLoopback,
                home_epoch: epoch,
                created_at_ms: chrono::Utc::now().timestamp_millis(),
                priority: TransitionPriority::Background,
                input,
            })
            .await?;
        Ok(())
    }

    pub async fn local_state(&self, actor: &str) -> anyhow::Result<Option<Value>> {
        let (service, scope) = self.local().await;
        let actor = actor.to_owned();
        tokio::task::spawn_blocking(move || service.actor_state(&actor, &scope)).await?
    }

    async fn local(&self) -> (Arc<dyn backend::HomeAdmissionBackend>, String) {
        let home = self.home.lock().await;
        (home.service.clone(), home.home_id.clone())
    }
}
