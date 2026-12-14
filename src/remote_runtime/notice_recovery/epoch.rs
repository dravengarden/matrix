//! Dispatch worker-epoch liveness for notice recovery.

impl crate::remote_runtime::RemoteRuntime {
    /// Whether `epoch` is the live worker epoch this runtime holds for
    /// `session_id`. A notice whose recorded dispatch epoch is not live (and
    /// that has no persisted in-flight prompt) can never be confirmed.
    #[must_use]
    pub fn dispatch_epoch_is_live(&self, session_id: &str, epoch: Option<&str>) -> bool {
        let Some(epoch) = epoch else {
            return false;
        };
        self.shared
            .workers
            .lock()
            .get(session_id)
            .is_some_and(|worker| worker.worker_epoch == epoch)
    }
}
