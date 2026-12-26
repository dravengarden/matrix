//! A Home that runs the real Automation Pack, for the tests of automations.
use super::*;
use crate::server::automations::{self, COMPONENT};

pub(crate) struct Automations {
    dir: tempfile::TempDir,
    config: Vec<u8>,
    opened: OpenedHomeAdmission,
}

/// Open the Home as the Controller does, which finds out about a restore.
async fn open(
    config: &[u8],
    dir: &std::path::Path,
    state: &crate::server::AppState,
) -> OpenedHomeAdmission {
    let origins = state.store.as_ref().unwrap().origins().clone();
    origins.locate(dir.join("state"));
    let auth = |_: &str| Ok((profile(), Offline));
    let opened = open_config(
        config,
        Arc::new(|_| Ok(())),
        None,
        None,
        auth,
        Some(origins),
    );
    Box::pin(opened).await.unwrap()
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
        let opened = open(&config, dir.path(), state).await;
        http(&opened, DEPLOY, request(&pack, None), StatusCode::OK).await;
        // Automations work under the storm guard, whether or not a session has moved.
        opened.guard().await;
        automations::install(state, &opened.service).await;
        Self {
            dir,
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
        self,
        state: &Arc<crate::server::AppState>,
    ) -> (Self, tokio::sync::watch::Sender<bool>) {
        self.reopen(state, false).await
    }

    /// Copy the ledger, as a backup does.
    pub(crate) fn back_up(&self) {
        let mut backup = self.opened.checkpoints.backup().unwrap();
        backup.vacuum_into(&self.dir.path().join("copy")).unwrap();
    }

    /// As [`Self::restart`], with the copy put back in between.
    pub(crate) async fn restore(
        self,
        state: &Arc<crate::server::AppState>,
    ) -> (Self, tokio::sync::watch::Sender<bool>) {
        self.reopen(state, true).await
    }

    async fn reopen(
        mut self,
        state: &Arc<crate::server::AppState>,
        restore: bool,
    ) -> (Self, tokio::sync::watch::Sender<bool>) {
        self.opened.shutdown().await.unwrap();
        // The next Home needs the locks of this one.
        let old = self.opened;
        drop(old);
        if restore {
            let home = self.dir.path().join("state");
            for suffix in ["-wal", "-shm"] {
                let _ = std::fs::remove_file(home.join(format!("home.sqlite3{suffix}")));
            }
            std::fs::copy(self.dir.path().join("copy"), home.join("home.sqlite3")).unwrap();
        }
        self.opened = open(&self.config, self.dir.path(), state).await;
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
