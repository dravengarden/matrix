//! A Home that runs the real Automation Pack, for the tests of automations.
use super::*;
use crate::server::automations::{self, COMPONENT};

pub(crate) struct Automations {
    _dir: tempfile::TempDir,
    config: Vec<u8>,
    opened: OpenedHomeAdmission,
}

impl Automations {
    /// Give `state` automations. Nothing runs their effects.
    pub(crate) async fn install(state: &Arc<crate::server::AppState>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut pack: Value = serde_json::from_str(include_str!(
            "../../../../../contracts/actor-sdk-v1/automation/automation.pack.json"
        ))
        .unwrap();
        assert_eq!(pack["component_id"], COMPONENT);
        pack["host_id"] = json!("home");
        let mut config: Value = serde_json::from_slice(&settings(dir.path(), &[&pack])).unwrap();
        config["pack_runtime"]["component_id"] = json!(COMPONENT);
        let config = serde_json::to_vec(&config).unwrap();
        let opened = start(&config).await.unwrap();
        http(&opened, DEPLOY, request(&pack, None), StatusCode::OK).await;
        automations::install(state, &opened.service).await;
        Self {
            _dir: dir,
            config,
            opened,
        }
    }

    pub(crate) fn service(&self) -> &Arc<HomeAdmissionHttpService> {
        &self.opened.service
    }

    /// Stop this Home and start one on the same state for a new Controller,
    /// which then also runs the effects.
    pub(crate) async fn restart(
        mut self,
        state: &Arc<crate::server::AppState>,
    ) -> (Self, tokio::sync::watch::Sender<bool>) {
        self.opened.shutdown().await.unwrap();
        // The next Home needs the locks of this one.
        let old = self.opened;
        drop(old);
        self.opened = start(&self.config).await.unwrap();
        let effects = automations::install(state, &self.opened.service).await;
        let (stop, stopped) = tokio::sync::watch::channel(false);
        self.opened.service.start_actors(effects, stopped).await;
        (self, stop)
    }

    /// The outcome and the number of attempts of one effect.
    pub(crate) fn effect(&self, id: &str) -> Option<(String, i64)> {
        self.opened
            .checkpoints
            .with_reader(|db| {
                let mut found = db.prepare(
                    "SELECT outcome, attempt_generation FROM effects WHERE effect_id=?1",
                )?;
                let mut rows = found.query([id])?;
                let row = rows.next()?;
                Ok(row.map(|row| (row.get(0).unwrap(), row.get(1).unwrap())))
            })
            .unwrap()
    }

    pub(crate) async fn close(self) {
        self.opened.shutdown().await.unwrap();
    }
}
