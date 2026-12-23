//! One deadline for the whole stop of the Controller.
//!
//! systemd kills the process 30 seconds after it asked it to stop
//! (`TimeoutStopSec`). The store writer drains last, so everything before it
//! shares one deadline and is cut there. What is left belongs to the writer.
use std::{
    future::Future,
    sync::{Arc, OnceLock},
    time::Duration,
};

use tokio::{sync::watch, time::Instant};

/// Requests, actors and what else `serve_axum` started.
pub const SERVING: Duration = Duration::from_secs(7);
/// Everything before the store writer. Its own limits are 10 seconds to drain,
/// and at most 6.25 more to stop its thread and the collector before it.
pub const TASKS: Duration = Duration::from_secs(9);
/// After the writer: the collector of eval captures.
pub const CAPTURE: Duration = Duration::from_secs(1);

/// The signal to stop, and the deadline that counts from it.
#[must_use]
pub fn channel() -> (watch::Sender<bool>, watch::Receiver<bool>, StopDeadline) {
    let (signal, shutdown) = watch::channel(false);
    (signal, shutdown.clone(), StopDeadline::new(shutdown))
}

/// Counts from the signal, whoever sees it first.
#[derive(Clone)]
pub struct StopDeadline {
    shutdown: watch::Receiver<bool>,
    began: Arc<OnceLock<Instant>>,
}

impl StopDeadline {
    #[must_use]
    pub fn new(shutdown: watch::Receiver<bool>) -> Self {
        Self {
            shutdown,
            began: Arc::default(),
        }
    }

    /// `share` after the signal. Pending until there is one.
    async fn passed(&self, share: Duration) {
        // A dropped sender means that the start failed, which ends it as well.
        let _ = self.shutdown.clone().wait_for(|stop| *stop).await;
        let began = *self.began.get_or_init(Instant::now);
        tokio::time::sleep_until(began + share).await;
    }

    /// Run `step` until it ends, or until `share` after the signal. `None`
    /// when it was cut.
    pub async fn within<T>(
        &self,
        share: Duration,
        name: &'static str,
        step: impl Future<Output = T>,
    ) -> Option<T> {
        tokio::select! {
            biased;
            done = step => Some(done),
            () = self.passed(share) => {
                tracing::warn!(step = name, ?share, "cut at the deadline of the stop");
                None
            }
        }
    }
}
