//! Idle hibernation helpers and connection binding for [`super::RemoteRuntime`].

use std::sync::atomic::Ordering;

use super::RemoteRuntime;
use crate::machine_control::ConnectionToken;
use crate::runtime_wire::CoreCommand;

impl RemoteRuntime {
    /// Release an idle session's worker on its Machine without deleting the session.
    pub fn hibernate(&self, session_id: &str) {
        self.hibernate_epoch(session_id, None);
    }

    pub fn hibernate_epoch(&self, session_id: &str, expected_worker_epoch: Option<String>) {
        if self
            .shared
            .pending
            .lock()
            .has_pending_hibernation(session_id)
        {
            return;
        }
        let command_id = self.next_id("hibernate");
        let cmd = CoreCommand::HibernateSession {
            session_id: session_id.to_owned(),
            command_id: command_id.clone(),
            expected_worker_epoch,
        };
        self.queue(command_id, cmd);
    }

    /// Record whether this runtime's Machine host advertised epoch-bound
    /// `HibernateSession` enforcement on upgrade.
    pub fn set_hibernation_epoch_supported(&self, supported: bool) {
        self.shared
            .hibernation_epoch_supported
            .store(supported, Ordering::Release);
    }

    #[must_use]
    pub fn supports_hibernation_epoch(&self) -> bool {
        self.shared
            .hibernation_epoch_supported
            .load(Ordering::Acquire)
    }

    /// Bind this runtime 1-to-1 with its authenticated `MachineControl`
    /// connection registration before inserting it into `RuntimeRouter`.
    pub fn attach_connection(&self, token: ConnectionToken) {
        *self.shared.connection.lock() = Some(token);
    }

    #[must_use]
    pub fn connection_token(&self) -> Option<ConnectionToken> {
        self.shared.connection.lock().clone()
    }

    pub fn hibernation_pending(&self, session_id: &str) -> bool {
        self.shared
            .pending
            .lock()
            .has_pending_hibernation(session_id)
    }

    /// Hibernate idle native-only workers for `(owner, account_id)` whose
    /// effective credential generation is strictly older than `new_generation`
    /// without interrupting busy turns or eagerly relaunching them. Requires
    /// Machine protocol 69+ and epoch-bound hibernation so older Machines never
    /// retire a working incumbent whose donor relaunch would be refused.
    pub fn hibernate_stale_native_workers(
        &self,
        owner: &str,
        account_id: &crate::provider_account::ProviderAccountId,
        new_generation: u64,
    ) -> usize {
        if account_id.is_default()
            || new_generation == 0
            || self.shared.machine_protocol
                < crate::machine_protocol::NATIVE_CREDENTIAL_DONOR_PROTOCOL_VERSION
            || !self.supports_hibernation_epoch()
        {
            return 0;
        }
        let targets: Vec<(String, String)> = {
            let pending = self.shared.pending.lock();
            let workers = self.shared.workers.lock();
            workers
                .values()
                .filter_map(|worker| {
                    let has_queued_prompt = pending.iter_with_versions().any(|(_, _, cmd)| {
                        matches!(
                            cmd,
                            CoreCommand::Prompt { session_id, .. } if session_id == &worker.session_id
                        )
                    });
                    if !super::native_donor::worker_is_strictly_idle_for_donor_cutover(
                        &self.shared,
                        worker,
                    ) || has_queued_prompt
                    {
                        return None;
                    }
                    if self.shared.hub.output_is_behind(&worker.session_id) {
                        // Its next prompt starts one with the new login.
                        tracing::info!(session = %worker.session_id, "a worker keeps its old login until its output is stored");
                        return None;
                    }
                    let launch = worker.launch.as_ref()?;
                    if launch.provider_account_id != *account_id
                        || !crate::provider_account::native_only(&launch.provider)
                        || crate::account_controls::keeps_conversation_across_sign_ins(
                            &launch.provider,
                        )
                    {
                        return None;
                    }
                    let effective = launch
                        .provider_credential_auth_generation
                        .or(launch.provider_auth_generation)?;
                    if effective >= new_generation {
                        return None;
                    }
                    let info = self.shared.hub.session_info(&worker.session_id)?;
                    if info.meta.owner_user_id.as_deref() != Some(owner) {
                        return None;
                    }
                    Some((worker.session_id.clone(), worker.worker_epoch.clone()))
                })
                .collect()
        };
        let count = targets.len();
        for (session_id, worker_epoch) in targets {
            self.hibernate_epoch(&session_id, Some(worker_epoch));
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::super::snapshot::apply_snapshot;
    use super::super::tests::snapshot;
    use super::RemoteRuntime;
    use crate::agent_model::Status;
    use crate::core::Hub;
    use crate::runtime_wire::WorkerState;

    /// One session whose failed turn left its worker alive, put to sleep.
    fn asleep_after_failure(
        provider: &str,
    ) -> (
        Hub,
        std::sync::Arc<RemoteRuntime>,
        tokio::sync::mpsc::Receiver<crate::core::DispatchReq>,
    ) {
        let hub = Hub::new();
        hub.pin_test_runtime(&format!("{provider}=local"));
        hub.create_local_session(
            "s".into(),
            provider.into(),
            "/tmp".into(),
            "test".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        hub.set_dispatch_tx(tx);
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        hub.set_status("s", Status::Crashed, Some("rate_limited".into()));
        hub.set_recoverable_live_worker("s", true);
        sleep(&runtime, provider);
        (hub, runtime, rx)
    }

    fn sleep(runtime: &RemoteRuntime, provider: &str) {
        let mut worker = snapshot("s");
        worker.state = WorkerState::Exited;
        worker.current_turn_id = None;
        worker.exit_detail = Some("hibernated".to_owned());
        let launch = worker.launch.as_mut().unwrap();
        provider.clone_into(&mut launch.provider);
        assert!(apply_snapshot(&runtime.shared, &worker));
    }

    fn queue_unasked(hub: &Hub) {
        hub.requeue_prompt(
            "s",
            "nobody asked now".into(),
            vec![],
            Some("later".into()),
            None,
            None,
        );
    }

    #[tokio::test]
    async fn an_antigravity_worker_asleep_after_a_failure_keeps_the_failure() {
        let (hub, runtime, mut rx) = asleep_after_failure("antigravity");
        let meta = hub.session_info("s").unwrap().meta;
        assert_eq!(meta.status, Status::Crashed);
        assert!(!meta.recoverable_live_worker);
        assert_eq!(
            hub.latest_crash_detail("s").as_deref(),
            Some("rate_limited")
        );

        queue_unasked(&hub);
        // The same report again, as after a reconnect.
        sleep(&runtime, "antigravity");
        assert!(
            rx.try_recv().is_err(),
            "queued work must not start a worker"
        );
        assert_eq!(hub.status("s"), Some(Status::Crashed));

        // A slow stop shows a plain exit before the confirmed report.
        hub.set_status("s", Status::Exited, None);
        sleep(&runtime, "antigravity");
        assert!(rx.try_recv().is_err(), "nor after a slow stop");
        assert_eq!(hub.status("s"), Some(Status::Exited));
    }

    #[tokio::test]
    async fn sleep_after_a_failure_is_unchanged_for_other_providers() {
        for provider in ["claude-code", "codex"] {
            let (hub, _runtime, _rx) = asleep_after_failure(provider);
            assert_eq!(hub.status("s"), Some(Status::Exited), "{provider}");
        }
    }
}
