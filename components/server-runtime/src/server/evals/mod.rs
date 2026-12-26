//! Controller lifecycle for the Evals lanes.

pub mod compare;
pub mod drilldown;
pub mod exemplars;
pub mod health;
pub mod maintenance;
pub mod metric;
pub mod overview;
pub mod projectors;
mod query;
pub mod registry;
pub mod registry_read;
mod vela;

use std::sync::{Arc, OnceLock};

use anyhow::{Context as _, Result};
use tokio::{sync::watch, task::JoinHandle};

use super::state::AppState;
use crate::config::schema::EVALS_MODE;
use crate::store::eval_facts::{
    EvalsMode,
    capture::{EvalCapture, take_dirty_sessions},
};
use crate::vela::sql::Reader;

#[cfg(target_os = "linux")]
type Comparison = (
    Arc<crate::pack_views::View>,
    Arc<crate::pack_views::Comparisons>,
);

/// The connection of the Evals reads to Vela. Without one they answer with an
/// error, and capture and projection go on.
#[derive(Default)]
pub struct Evals {
    reader: OnceLock<Reader>,
    #[cfg(target_os = "linux")]
    comparison: parking_lot::RwLock<Option<Comparison>>,
}

#[cfg(target_os = "linux")]
impl Evals {
    /// Called only by trusted release wiring after verification. No version
    /// is selected by default. Keep counts tied to the version that ran.
    pub fn compare_with(
        &self,
        view: Option<Arc<crate::pack_views::View>>,
    ) -> Arc<crate::pack_views::Comparisons> {
        let counts = Arc::new(crate::pack_views::Comparisons::default());
        *self.comparison.write() = view.map(|v| (v, counts.clone()));
        counts
    }

    fn observe(
        &self,
        scope: &query::Scope,
        now: i64,
        tag: &'static str,
    ) -> Option<query::observation::Observation> {
        let (view, counts) = self.comparison.read().clone()?;
        query::observation::Observation::new(&view, scope, now, tag, counts)
    }
}

impl Evals {
    fn reader(&self) -> Option<&Reader> {
        self.reader.get()
    }

    pub fn connect(&self, reader: Reader) {
        if self.reader.set(reader).is_err() {
            tracing::error!("evals are connected to Vela already");
        }
    }
}

pub fn install(
    state: &AppState,
    shutdown: watch::Receiver<bool>,
    collector: Option<&str>,
    reader: Option<Reader>,
) -> Result<Option<JoinHandle<()>>> {
    let copy = collector.map(vela::Copy::new).transpose()?;
    if let Some(reader) = reader {
        state.evals.connect(reader);
    }
    let Some(store) = &state.store else {
        return Ok(None);
    };
    let mode =
        EvalsMode::parse(&state.service_config.get(&EVALS_MODE)).context("invalid evals mode")?;
    store.set_evals_mode(mode);
    let capture = EvalCapture::install(store.clone(), mode)?;
    if let Some(copy) = copy.filter(|_| mode.enabled()) {
        tokio::spawn(copy.run(store.clone(), state.shutdown.clone()));
    }
    Ok(Some(tokio::spawn(
        async move { capture.run(shutdown).await },
    )))
}

pub async fn join_capture(task: Option<JoinHandle<()>>) {
    if let Some(task) = task
        && let Err(error) = task.await
    {
        tracing::error!(%error, "eval capture collector failed during shutdown");
    }
}

#[must_use]
pub fn start(state: &Arc<AppState>) -> Vec<JoinHandle<()>> {
    if !state
        .store
        .as_ref()
        .is_some_and(|store| store.evals_mode().enabled())
    {
        return Vec::new();
    }
    vec![
        tokio::spawn(projectors::run(Arc::clone(state), take_dirty_sessions())),
        tokio::spawn(health::run(Arc::clone(state))),
    ]
}
