//! Machine-side session agent identity and handle-bound observations.

use super::Broker;

fn verify_registration_owner(
    owner: &crate::machine_plugins::session_agents::LaunchOwner,
    peer_pid: Option<u32>,
) -> Result<()> {
    ensure!(
        owner
            .boot
            .zip(crate::boot_identity::current()?)
            .is_none_or(|(old, now)| old == now),
        "worker belongs to a previous boot"
    );
    ensure!(
        owner
            .pid
            .zip(peer_pid)
            .is_none_or(|(expected, actual)| expected == actual),
        "worker process owner changed"
    );
    Ok(())
}

impl Broker {
    pub(super) fn admitted_snapshot_for_peer(
        &self,
        session: &str,
        connection_id: u64,
        epoch: &str,
    ) -> Option<crate::runtime_wire::WorkerSnapshot> {
        self.workers
            .lock()
            .get(session)
            .filter(|peer| peer.connection_id == connection_id && peer.epoch == epoch)
            .map(|peer| peer.snapshot.clone())
    }

    /// Read the agent number only from the handle that owns this connection.
    /// The nested option distinguishes an absent handle from legacy agent one.
    pub(super) fn worker_agent_no(
        &self,
        session: &str,
        connection_id: u64,
        epoch: &str,
    ) -> Option<Option<u32>> {
        self.workers
            .lock()
            .get(session)
            .filter(|worker| worker.connection_id == connection_id && worker.epoch == epoch)
            .map(|worker| worker.agent_no)
    }
}

use std::sync::Arc;

use crate::{
    machine_protocol::session_agents::{AdvanceReceipt, AgentRef, ExitProof, Journal, Outcome},
    provider_account::SessionAgentKey,
    runtime_wire::StartSession,
};
use anyhow::{Context as _, Result, ensure};

use super::{DurableStateView, SpawnMode, worker_unit_name};

fn conflict(journal: Journal) -> Outcome {
    Outcome::Conflict {
        current: journal.current,
        last: journal.last,
    }
}

fn refused(reason: impl Into<String>) -> Outcome {
    Outcome::Refused {
        pre_effect: true,
        reason: reason.into(),
    }
}

impl Broker {
    pub(super) fn verify_agent_declaration(&self, session: &mut StartSession) -> Result<()> {
        if crate::machine_floor::required(&session.provider) {
            ensure!(
                !session.provider_generation_digest.is_empty(),
                "machine_floor_missing_generation"
            );
            self.args
                .provider_store
                .require_custody(&session.provider)?;
        }
        crate::machine_floor::p10_runtime::check_session_agent_declaration(session)?;
        self.verify_agent_identity(session)
    }

    /// Verify the launch a connected worker reports about itself. Surviving
    /// workers report once, right after a Machine restart and before the
    /// Controller can issue the first egress witness, so a live floor must not
    /// be required here: dropping that report leaves the worker without a
    /// launch and every later Ensure refuses it. Adoption grants no vendor
    /// work; `floor_prompt_allowed` still checks the live floor per delivery.
    pub(super) fn verify_reported_launch(&self, launch: &mut StartSession) -> bool {
        let verified = if crate::machine_floor::required(&launch.provider)
            && launch.provider_generation_digest.is_empty()
        {
            Err(anyhow::anyhow!("machine_floor_missing_generation"))
        } else {
            self.verify_agent_identity(launch)
        };
        if let Err(error) = &verified {
            tracing::warn!(session = %launch.session_id, %error, "refused a worker's reported launch");
        }
        verified.is_ok()
    }

    fn verify_agent_identity(&self, session: &mut StartSession) -> Result<()> {
        let journal = self
            .args
            .provider_store
            .session_agent_journal(&SessionAgentKey::new(&session.session_id, 1))?;
        let current = journal.current_key().agent_no();
        let outer = self
            .controller
            .lock()
            .as_ref()
            .and_then(|controller| controller.outer_machine_protocol);
        ensure!(
            current == 1
                || outer
                    .is_none_or(|protocol| protocol
                        >= crate::machine_protocol::SESSION_AGENTS_PROTOCOL_VERSION),
            "machine_runtime_upgrade_required"
        );
        if let Some(recorded) = journal.current {
            ensure!(
                session.agent_no.unwrap_or(1) == current
                    && session.provider == recorded.provider
                    && session.provider_account_id == recorded.provider_account_id,
                "agent_identity_changed"
            );
        } else {
            ensure!(session.agent_no.unwrap_or(1) == 1, "agent_identity_changed");
        }
        session.agent_no = (current != 1).then_some(current);
        self.args.provider_store.check_custody_session(
            &session.provider,
            &session.provider_account_id,
            &session.agent_key(),
        )
    }

    pub(super) fn current_agent_account_matches(
        &self,
        session: &str,
        provider: &str,
        account: &crate::provider_account::ProviderAccountId,
    ) -> Result<bool> {
        let store = &self.args.provider_store;
        let key = store.current_agent_key(session)?;
        let journal = store.session_agent_journal(&key)?;
        Ok(journal.current.is_none_or(|agent| {
            agent.provider == provider && &agent.provider_account_id == account
        }))
    }

    pub(super) fn begin_agent_launch_owner(
        &self,
        session: &StartSession,
        command: &mut tokio::process::Command,
    ) -> Result<crate::machine_plugins::session_agents::LaunchOwner> {
        self.confirm_direct_launch_absence(&session.session_id)?;
        let owner = crate::machine_plugins::session_agents::LaunchOwner {
            session_id: session.session_id.clone(),
            agent_no: session.agent_key().agent_no(),
            epoch: uuid::Uuid::new_v4().to_string(),
            direct: self.args.spawn_mode == SpawnMode::Direct,
            boot: crate::boot_identity::current()?,
            pid: None,
            exited: false,
        };
        command.arg("--worker-epoch").arg(&owner.epoch);
        self.args
            .provider_store
            .persist_agent_launch_owner(&owner)?;
        Ok(owner)
    }

    pub(super) fn settle_nonstart_agent_launch(
        &self,
        mut owner: crate::machine_plugins::session_agents::LaunchOwner,
        failed: bool,
    ) -> Result<crate::machine_plugins::session_agents::LaunchOwner> {
        if failed {
            // spawn_bound returns Err only before spawning or when spawn itself
            // fails. Preserve unresolved proof if this write cannot persist.
            owner.exited = true;
            self.args
                .provider_store
                .persist_agent_launch_owner(&owner)?;
        }
        Ok(owner)
    }

    pub(super) fn note_agent_launch_pid(
        &self,
        owner: &mut crate::machine_plugins::session_agents::LaunchOwner,
        pid: Option<u32>,
    ) {
        if let Some(pid) = pid {
            owner.pid = Some(pid);
            if let Err(error) = self.args.provider_store.persist_agent_launch_owner(owner) {
                tracing::error!(%error, "Direct launch PID receipt unconfirmed");
            }
        }
    }

    pub(super) fn verify_reset_agent(&self, session: &mut StartSession, command_id: &str) -> bool {
        match self.verify_agent_declaration(session) {
            Ok(()) => true,
            Err(error) => {
                self.command_rejected(
                    &session.session_id,
                    command_id.to_owned(),
                    error.to_string(),
                );
                false
            }
        }
    }

    /// Caller holds the session lifecycle gate. An old operation cannot replay
    /// an accepted reset receipt for a successor or claim its account admission.
    pub(super) fn validate_reset_admission(
        &self,
        session: &StartSession,
        command: &str,
        use_staged: bool,
    ) -> bool {
        self.verify_reset_agent(&mut session.clone(), command)
            && self.reset_admission_ready(&session.session_id, command, use_staged)
    }

    pub(super) async fn claim_current_reset_worker(
        &self,
        session: &StartSession,
        command: &str,
        use_staged: bool,
        required: bool,
    ) -> Option<Option<crate::account_admission::Lease>> {
        let gate = self.session_lifecycle_gate(&session.session_id);
        let _guard = gate.lock().await;
        let mut validated = session.clone();
        if !self.verify_reset_agent(&mut validated, command)
            || (required && !self.reset_admission_ready(&session.session_id, command, use_staged))
        {
            return None;
        }
        match self.claim_worker_replacement(&validated) {
            Ok(lease) => Some(lease),
            Err(error) => {
                self.reject_admission_command(&session.session_id, command.to_owned(), &error);
                None
            }
        }
    }

    pub(super) async fn verify_reset_agent_preflight(
        &self,
        session: &mut StartSession,
        command_id: &str,
    ) -> bool {
        let gate = self.session_lifecycle_gate(&session.session_id);
        let _guard = gate.lock().await;
        self.verify_reset_agent(session, command_id)
    }

    /// Before registering a predecessor peer, bind its authenticated socket
    /// PID to the actual process-group or unit owner under the lifecycle gate.
    pub(super) async fn adopt_agent_registration(
        self: &Arc<Self>,
        session: &str,
        epoch: &str,
        peer_pid: Option<u32>,
    ) -> Result<()> {
        ensure!(
            !self.cancelled_sessions.lock().contains(session) && !self.permanently_deleted(session),
            "session was deleted"
        );
        let store = &self.args.provider_store;
        let key = store.current_agent_key(session)?;
        if self.args.spawn_mode == SpawnMode::Direct {
            // No await while the PID lock is held. If crossing from systemd,
            // prove that exact old record's unit gone and recheck on entry.
            let previous = store.agent_launch_owner(session)?;
            let inactive = if let Some(owner) = previous.filter(|owner| !owner.direct) {
                let unit = format!("{}.service", worker_unit_name(&self.args.socket, session));
                ensure!(
                    super::systemd_exit::unit_inactive(&unit).await?,
                    "previous worker unit exit unconfirmed"
                );
                Some(owner.epoch)
            } else {
                None
            };
            return self.adopt_direct_registration(
                &key,
                epoch,
                peer_pid,
                inactive.as_deref(),
                || {},
            );
        }
        let owner = store.agent_launch_owner(session)?;
        if let Some(owner) = owner.as_ref().filter(|owner| {
            !owner.exited && owner.agent_no == key.agent_no() && owner.epoch == epoch
        }) {
            verify_registration_owner(owner, peer_pid)?;
            return Ok(());
        }
        ensure!(
            key.agent_no() == 1 && store.session_agent_journal(&key)?.current.is_none(),
            "worker has no verified agent launch"
        );
        let pid = peer_pid.context("legacy worker process ownership unavailable")?;
        if owner.as_ref().is_some_and(|owner| owner.direct) {
            let _workers = self.direct_worker_pids.lock();
            self.confirm_direct_launch_absence(session)?;
        }
        let unit = format!("{}.service", worker_unit_name(&self.args.socket, session));
        ensure!(
            super::systemd_exit::unit_owns_worker(&unit, pid).await?,
            "legacy worker unit owner unconfirmed"
        );
        store.persist_agent_launch_owner(&crate::machine_plugins::session_agents::LaunchOwner {
            session_id: session.into(),
            agent_no: 1,
            epoch: epoch.into(),
            direct: false,
            boot: crate::boot_identity::current()?,
            pid: Some(pid),
            exited: false,
        })
    }

    fn adopt_direct_registration(
        self: &Arc<Self>,
        key: &SessionAgentKey,
        epoch: &str,
        peer_pid: Option<u32>,
        inactive_unit_epoch: Option<&str>,
        before_persist: impl FnOnce(),
    ) -> Result<()> {
        let session = key.session_id();
        let store = &self.args.provider_store;
        let declared = super::direct_era::settlement::declared_accounts(self, session);
        // Launch persistence + spawn and child reaping use this same lock.
        // Read the owner only after taking it; do not publish from a stale read.
        let mut workers = self.direct_worker_pids.lock();
        let previous = store.agent_launch_owner(session)?;
        let matching = previous.as_ref().filter(|owner| {
            owner.direct
                && !owner.exited
                && owner.agent_no == key.agent_no()
                && owner.epoch == epoch
        });
        let pid = peer_pid
            .or_else(|| matching.and_then(|owner| owner.pid))
            .context("Direct worker process ownership unavailable")?;
        ensure!(
            workers.get(session).is_none_or(|known| *known == pid),
            "Direct process owner changed"
        );
        let actual =
            rustix::process::Pid::from_raw(i32::try_from(pid)?).context("invalid worker pid")?;
        ensure!(
            rustix::process::getpgid(Some(actual))? == actual,
            "Direct worker is not its process group owner"
        );
        let changed = matching.is_none_or(|owner| owner.pid != Some(pid));
        let owner = if let Some(owner) = matching {
            verify_registration_owner(owner, peer_pid)?;
            let mut owner = owner.clone();
            owner.pid = Some(pid);
            owner
        } else {
            ensure!(
                !workers.contains_key(session),
                "replacement launch already owns Direct worker"
            );
            ensure!(
                key.agent_no() == 1 && store.session_agent_journal(key)?.current.is_none(),
                "worker has no verified agent launch"
            );
            if let Some(previous) = &previous {
                if previous.direct {
                    self.confirm_direct_launch_absence(session)?;
                } else {
                    ensure!(
                        inactive_unit_epoch == Some(previous.epoch.as_str()),
                        "previous unit ownership changed"
                    );
                }
            }
            crate::machine_plugins::session_agents::LaunchOwner {
                session_id: session.into(),
                agent_no: key.agent_no(),
                epoch: epoch.into(),
                direct: true,
                boot: crate::boot_identity::current()?,
                pid: Some(pid),
                exited: false,
            }
        };
        if changed {
            before_persist();
            store.persist_agent_launch_owner(&owner)?;
        }
        // Adoption binds this one peer; it is never predecessor-era proof.
        let first = workers.insert(session.into(), pid).is_none();
        if let Some(slot) = self.bind_adopted_settlement(key, &owner.epoch, pid, &declared, first) {
            // An adopted worker has no Child reaper in this broker. Install a
            // group-exit observer before returning its live PID to stop/replace.
            tokio::spawn(super::direct_era::settlement::observe_adopted_direct_exit(
                Arc::downgrade(self),
                owner,
                pid,
                slot,
            ));
        }
        Ok(())
    }

    pub(super) fn registration_agent_key(
        &self,
        session: &str,
        epoch: &str,
    ) -> Result<SessionAgentKey> {
        let store = &self.args.provider_store;
        let key = store.current_agent_key(session)?;
        if let Some(owner) = store.agent_launch_owner(session)? {
            ensure!(
                !owner.exited && owner.agent_no == key.agent_no() && owner.epoch == epoch,
                "worker registration does not match durable launch"
            );
        } else {
            // Only a never-advanced predecessor may adopt pre-protocol-73 workers.
            ensure!(
                store.session_agent_journal(&key)?.current.is_none(),
                "worker has no verified agent launch"
            );
        }
        Ok(key)
    }

    pub(super) fn confirm_direct_launch_absence(&self, session: &str) -> Result<()> {
        let store = &self.args.provider_store;
        if let Some(mut owner) = store.agent_launch_owner(session)?
            && owner.direct
            && !owner.exited
        {
            let rebooted = owner
                .boot
                .zip(crate::boot_identity::current()?)
                .is_some_and(|(old, now)| old != now);
            let group_absent = owner
                .pid
                .is_some_and(|pid| !super::direct_worker_group_exists(pid));
            ensure!(
                rebooted || group_absent,
                "durable Direct worker exit unconfirmed"
            );
            owner.exited = true;
            store.persist_agent_launch_owner(&owner)?;
        }
        Ok(())
    }

    async fn verify_advance_exit(
        &self,
        from: &AgentRef,
        key: &SessionAgentKey,
    ) -> Result<ExitProof> {
        let session = key.session_id();
        self.check_deletion_journal()?;
        ensure!(
            !self.permanently_deleted_sessions.lock().contains(session)
                && !self.launching.lock().contains(session)
                && !self.workers.lock().contains_key(session)
                && !self.direct_worker_pids.lock().contains_key(session)
                && !self.direct_worker_trees.lock().contains(session)
                && !self.awaiting_reconnect.lock().contains(session)
                && !self.replacing.lock().contains_key(session)
                && !self.resetting_sessions.lock().contains_key(session),
            "worker tree exit unconfirmed"
        );
        ensure!(
            !self.has_any_crashed_drain_fence_for_session(session),
            "crashed worker teardown unsettled"
        );
        // Accounted workers must have their durable exact launch exit; a
        // never-launched/default-account session instead has no live owner.
        let store = &self.args.provider_store;
        self.confirm_direct_launch_absence(session)?;
        let exit = store.account_worker_exit(key)?;
        // The exact launch-tree receipt stays authoritative. Without it, the
        // proof must also cover workers an earlier broker started unrecorded.
        if self.args.spawn_mode == SpawnMode::Direct
            && !exit
                .as_ref()
                .is_some_and(|exit| exit.tree_exited && exit.account == from.provider_account_id)
        {
            self.prove_direct_era(session)?;
        }
        if let Some(exit) = exit {
            ensure!(
                exit.account == from.provider_account_id && exit.tree_exited,
                "worker tree exit unconfirmed"
            );
        }
        if self.args.spawn_mode == SpawnMode::SystemdUser
            || store
                .agent_launch_owner(session)?
                .is_some_and(|owner| !owner.direct)
        {
            let unit = format!("{}.service", worker_unit_name(&self.args.socket, session));
            ensure!(
                super::systemd_exit::unit_inactive(&unit).await?,
                "worker unit exit unconfirmed"
            );
        }
        let stopped = store.account_session_stopped(session)?;
        let cancelled = self.cancelled_sessions.lock().contains(session);
        ensure!(
            !cancelled || (stopped && self.account_quiesced_sessions.lock().contains(session)),
            "session lifecycle cancellation unsettled"
        );
        ensure!(
            !stopped
                || store
                    .account_worker_exit_current(session)?
                    .is_some_and(
                        |exit| exit.account == from.provider_account_id && exit.tree_exited
                    ),
            "account stop unsettled"
        );
        ensure!(
            store.admissions.worker_holder(key)?.is_none(),
            "account admission held"
        );
        ensure!(
            self.pending_commands
                .lock()
                .get(session)
                .is_none_or(|commands| commands.is_empty())
                && self
                    .pending_core_commands
                    .lock()
                    .get(session)
                    .is_none_or(|count| *count == 0)
                && self.retained_receiptless_uncertain(session).is_none(),
            "session effects unsettled"
        );
        Ok(ExitProof {
            tree_exited: true,
            stops_settled: true,
            admission_released: true,
        })
    }

    async fn advance_session_agent(
        self: &Arc<Self>,
        session: String,
        operation: String,
        from: AgentRef,
        to: AgentRef,
    ) -> Result<Outcome> {
        if from.agent_no == 0
            || to.agent_no == 0
            || from.agent_no == to.agent_no
            || !crate::managed_calls::valid_id(&session)
            || !crate::managed_calls::valid_id(&operation)
        {
            return Ok(refused("invalid agent advance identity"));
        }
        let key = from.key(&session);
        let gate = self.session_lifecycle_gate(&session);
        let _guard = gate.lock().await;
        let store = &self.args.provider_store;
        let mut journal = store.session_agent_journal(&key)?;
        if let Some(last) = &journal.last
            && last.operation_id == operation
        {
            if last.from != from || last.to != to {
                return Ok(conflict(journal));
            }
            let receipt = last.clone();
            store.persist_session_agent_journal(&key, &journal)?;
            self.finish_agent_advance(&key);
            return Ok(Outcome::Advanced { receipt });
        }
        if journal.aborted.contains(&operation) {
            return Ok(refused("agent advance was aborted"));
        }
        if journal.superseded.contains(&operation) || !journal.matches_source(&from) {
            return Ok(conflict(journal));
        }
        if crate::machine_plugins::session_agents::agent_journal_exhausted(&journal) {
            return Ok(refused("session agent journal exhausted"));
        }
        let proof = match self.verify_advance_exit(&from, &key).await {
            Ok(proof) => proof,
            Err(error) => return Ok(refused(error.to_string())),
        };
        let receipt = AdvanceReceipt {
            operation_id: operation,
            from,
            to: to.clone(),
            from_exit: proof,
        };
        if let Some(old) = journal.last.replace(receipt.clone()) {
            journal.superseded.push(old.operation_id);
        }
        journal.current = Some(to);
        store.persist_session_agent_journal(&key, &journal)?;
        self.finish_agent_advance(&key);
        Ok(Outcome::Advanced { receipt })
    }

    fn finish_agent_advance(&self, from: &SessionAgentKey) {
        let session = from.session_id();
        let removed_old = {
            let mut sessions = self.sessions.lock();
            let old = sessions
                .get(session)
                .is_none_or(|launch| launch.agent_key() == *from);
            if old {
                sessions.remove(session);
            }
            old
        };
        // An exact replay received after the successor started cannot clear
        // the successor's own declaration or a later account stop.
        if removed_old {
            self.staged_reset_declarations.lock().remove(session);
            self.session_states.lock().remove(session);
            if !self
                .args
                .provider_store
                .account_session_stopped(session)
                .unwrap_or(true)
                && self.account_quiesced_sessions.lock().remove(session)
            {
                self.cancelled_sessions.lock().remove(session);
            }
        }
    }

    async fn abort_session_agent_advance(
        &self,
        session: String,
        operation: String,
    ) -> Result<Outcome> {
        if !crate::managed_calls::valid_id(&session) || !crate::managed_calls::valid_id(&operation)
        {
            return Ok(refused("invalid agent advance identity"));
        }
        let gate = self.session_lifecycle_gate(&session);
        let _guard = gate.lock().await;
        let store = &self.args.provider_store;
        let key = store.current_agent_key(&session)?;
        let mut journal = store.session_agent_journal(&key)?;
        if let Some(last) = &journal.last
            && last.operation_id == operation
        {
            let receipt = last.clone();
            store.persist_session_agent_journal(&key, &journal)?;
            self.finish_agent_advance(&receipt.from.key(&session));
            return Ok(Outcome::AlreadyAdvanced { receipt });
        }
        if journal.superseded.contains(&operation) {
            return Ok(conflict(journal));
        }
        if crate::machine_plugins::session_agents::agent_journal_exhausted(&journal) {
            store.persist_session_agent_journal(&key, &journal)?;
            return Ok(Outcome::Aborted);
        }
        if !journal.aborted.contains(&operation) {
            journal.aborted.push(operation);
        }
        store.persist_session_agent_journal(&key, &journal)?;
        Ok(Outcome::Aborted)
    }
}

impl DurableStateView {
    pub(crate) async fn advance_session_agent(
        &self,
        session: String,
        operation: String,
        from: AgentRef,
        to: AgentRef,
    ) -> Result<Outcome> {
        let broker = self
            .0
            .lock()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| anyhow::anyhow!("Session broker unavailable"))?;
        broker
            .advance_session_agent(session, operation, from, to)
            .await
    }
    pub(crate) async fn abort_session_agent_advance(
        &self,
        session: String,
        operation: String,
    ) -> Result<Outcome> {
        let broker = self
            .0
            .lock()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| anyhow::anyhow!("Session broker unavailable"))?;
        broker.abort_session_agent_advance(session, operation).await
    }
    pub(crate) async fn query_session_agent(&self, session: String) -> Result<Outcome> {
        let broker = self
            .0
            .lock()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| anyhow::anyhow!("Session broker unavailable"))?;
        let gate = broker.session_lifecycle_gate(&session);
        let _guard = gate.lock().await;
        let key = broker.args.provider_store.current_agent_key(&session)?;
        let journal = broker.args.provider_store.session_agent_journal(&key)?;
        Ok(Outcome::Observed { journal })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_broker::{
        MachineBrokerArgs, WorkerRegistration, recover_account_stops_with,
    };
    use crate::machine_plugins::MachinePluginStore;
    use crate::machine_protocol::Platform;
    use crate::provider_account::ProviderAccountId;
    use std::{collections::BTreeMap, path::Path, time::Duration};
    use tokio::sync::mpsc;

    fn broker(root: &Path) -> Arc<Broker> {
        Arc::new(Broker::new(MachineBrokerArgs {
            socket: root.join("broker.sock"),
            worker_command: "/bin/false".into(),
            desired_generation: "fixture".into(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::new(
                MachinePluginStore::new(root, Platform::Linux, "x86_64".into()).unwrap(),
            ),
            worktree_root: root.join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_millis(10),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }))
    }

    fn agent(agent_no: u32, account: ProviderAccountId) -> AgentRef {
        AgentRef {
            agent_no,
            provider: if agent_no == 1 {
                "codex"
            } else {
                "claude-code"
            }
            .into(),
            provider_account_id: account,
        }
    }

    async fn advance(broker: &Arc<Broker>, op: &str, from: AgentRef, to: AgentRef) -> Outcome {
        let store = &broker.args.provider_store;
        if store.agent_launch_owner("fixture").unwrap().is_none() {
            store
                .persist_agent_launch_owner(&crate::machine_plugins::session_agents::LaunchOwner {
                    session_id: "fixture".into(),
                    agent_no: from.agent_no,
                    epoch: "fixture-terminated".into(),
                    direct: true,
                    boot: crate::boot_identity::current().unwrap(),
                    pid: None,
                    exited: true,
                })
                .unwrap();
        }
        broker.clear_era_fence_for_test();
        broker
            .advance_session_agent("fixture".into(), op.into(), from, to)
            .await
            .unwrap()
    }

    fn named() -> ProviderAccountId {
        uuid::Uuid::new_v4().to_string().try_into().unwrap()
    }

    #[tokio::test]
    async fn durable_direct_launch_blocks_advance_and_stale_registration_after_restart() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let mut owner = crate::machine_plugins::session_agents::LaunchOwner {
            session_id: "fixture".into(),
            agent_no: 1,
            epoch: "old-worker".into(),
            direct: true,
            boot: crate::boot_identity::current().unwrap(),
            pid: None,
            exited: false,
        };
        first
            .args
            .provider_store
            .persist_agent_launch_owner(&owner)
            .unwrap();
        drop(first);
        let next = broker(root.path());
        let from = agent(1, Default::default());
        let to = agent(2, Default::default());
        assert!(matches!(
            advance(&next, "op", from.clone(), to.clone()).await,
            Outcome::Refused { .. }
        ));
        owner.exited = true;
        next.args
            .provider_store
            .persist_agent_launch_owner(&owner)
            .unwrap();
        assert!(matches!(
            advance(&next, "op", from, to).await,
            Outcome::Advanced { .. }
        ));
        assert!(
            next.registration_agent_key("fixture", "old-worker")
                .is_err()
        );
        owner.agent_no = 2;
        owner.epoch = "new-worker".into();
        owner.exited = false;
        next.args
            .provider_store
            .persist_agent_launch_owner(&owner)
            .unwrap();
        assert!(
            next.registration_agent_key("fixture", "old-worker")
                .is_err()
        );
        assert_eq!(
            next.registration_agent_key("fixture", "new-worker")
                .unwrap()
                .agent_no(),
            2
        );
    }

    #[tokio::test]
    async fn direct_legacy_adoption_survives_restart_and_rollback_epoch() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let from = agent(1, Default::default());
        let to = agent(2, Default::default());
        let mut command = identity_worker(&first, "fixture");
        let mut legacy = spawn(&mut command);
        assert!(matches!(
            first
                .advance_session_agent("fixture".into(), "unknown".into(), from.clone(), to.clone())
                .await
                .unwrap(),
            Outcome::Refused { .. }
        ));
        let pid = legacy.id().unwrap();
        first
            .adopt_agent_registration("fixture", "legacy", Some(pid))
            .await
            .unwrap();
        drop(first);
        let second = broker(root.path());
        assert!(matches!(
            second
                .advance_session_agent("fixture".into(), "live".into(), from.clone(), to.clone())
                .await
                .unwrap(),
            Outcome::Refused { .. }
        ));
        legacy.kill().await.unwrap();
        let mut replacement = spawn(&mut command);
        second
            .adopt_agent_registration("fixture", "rollback", replacement.id())
            .await
            .unwrap();
        assert_eq!(
            second
                .registration_agent_key("fixture", "rollback")
                .unwrap()
                .agent_no(),
            1
        );
        assert!(second.registration_agent_key("fixture", "legacy").is_err());
        let mut owner = second
            .args
            .provider_store
            .agent_launch_owner("fixture")
            .unwrap()
            .unwrap();
        owner.pid = None;
        second
            .args
            .provider_store
            .persist_agent_launch_owner(&owner)
            .unwrap();
        second
            .adopt_agent_registration("fixture", "rollback", replacement.id())
            .await
            .unwrap();
        assert_eq!(
            second
                .args
                .provider_store
                .agent_launch_owner("fixture")
                .unwrap()
                .unwrap()
                .pid,
            replacement.id()
        );
        let pid = replacement.id().unwrap();
        replacement.kill().await.unwrap();
        assert!(
            super::super::wait_for_direct_worker_exit(
                &second.direct_worker_pids,
                "fixture",
                pid,
                Duration::from_secs(2)
            )
            .await
        );
        assert!(matches!(
            second
                .advance_session_agent("fixture".into(), "after-exit".into(), from, to)
                .await
                .unwrap(),
            Outcome::Advanced { .. }
        ));
    }

    fn test_direct_child() -> tokio::process::Child {
        let mut command = tokio::process::Command::new("sleep");
        command.arg("60").kill_on_drop(true).process_group(0);
        command.spawn().unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn legacy_adoption_serializes_verify_and_publish_against_replacement_launch() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let mut legacy = test_direct_child();
        let pid = legacy.id().unwrap();
        let (verified_tx, verified_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let adopter = Arc::clone(&broker);
        let adoption = tokio::task::spawn_blocking(move || {
            adopter.adopt_direct_registration(
                &SessionAgentKey::new("fixture", 1),
                "legacy",
                Some(pid),
                None,
                || {
                    assert!(adopter.direct_worker_pids.try_lock().is_none());
                    verified_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                },
            )
        });
        verified_rx.await.unwrap();
        let replacement_broker = Arc::clone(&broker);
        let replacement = tokio::spawn(async move {
            let session = declaration(&agent(1, Default::default()));
            replacement_broker
                .launch_worker_process(
                    &session,
                    tokio::process::Command::new("/bin/false"),
                    None,
                    None,
                    None,
                )
                .await
        });
        tokio::task::yield_now().await;
        assert!(!replacement.is_finished());
        resume_tx.send(()).unwrap();
        adoption.await.unwrap().unwrap();
        assert!(replacement.await.unwrap().is_err());
        assert_eq!(
            broker
                .args
                .provider_store
                .agent_launch_owner("fixture")
                .unwrap()
                .unwrap()
                .epoch,
            "legacy"
        );
        legacy.kill().await.unwrap();
    }

    /// A process whose command name and arguments carry this broker's worker
    /// identity, as a worker an earlier broker started without a record.
    fn identity_worker(broker: &Broker, session: &str) -> tokio::process::Command {
        // The kernel names a process after the executed file. A script would
        // be named after its interpreter on macOS, so copy a real shell under
        // the worker name; `arg0` keeps a multi-call shell in its sh role.
        let bin = broker.args.socket.with_file_name("predecessor-bin");
        let worker = bin.join("cowboy-acp-worker");
        if !worker.exists() {
            std::fs::create_dir_all(&bin).unwrap();
            let shell = ["/bin/bash", "/bin/sh"]
                .into_iter()
                .find(|shell| Path::new(shell).exists())
                .unwrap();
            std::fs::copy(shell, &worker).unwrap();
        }
        let mut command = tokio::process::Command::new(worker);
        command
            .arg0("sh")
            .args(["-c", "read line", "cowboy-acp-worker"])
            .arg("--socket")
            .arg(&broker.args.socket)
            .arg("--session-id")
            .arg(session)
            .stdin(std::process::Stdio::piped())
            .kill_on_drop(true)
            .process_group(0);
        command
    }

    fn spawn(command: &mut tokio::process::Command) -> tokio::process::Child {
        // A concurrently forked test process may briefly hold the new script
        // open for writing.
        for _ in 0..100 {
            match command.spawn() {
                Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                result => return result.unwrap(),
            }
        }
        panic!("fixture script stayed busy");
    }

    async fn wait_until(mut condition: impl FnMut() -> bool) {
        for _ in 0..200 {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("condition not reached");
    }

    #[tokio::test]
    async fn rollback_gap_refuses_advance_until_current_direct_owner_exits() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let mut old = test_direct_child();
        let old_pid = old.id().unwrap();
        first
            .adopt_agent_registration("fixture", "before-rollback", Some(old_pid))
            .await
            .unwrap();
        old.kill().await.unwrap();
        assert!(
            super::super::wait_for_direct_worker_exit(
                &first.direct_worker_pids,
                "fixture",
                old_pid,
                Duration::from_secs(2)
            )
            .await
        );
        // A predecessor starts fresh processes without updating launch ownership.
        let mut predecessor = identity_worker(&first, "fixture");
        drop(first);
        let mut legacy = spawn(&mut predecessor);
        let mut stray = spawn(&mut predecessor);
        let next = broker(root.path());
        let from = agent(1, Default::default());
        let to = agent(2, Default::default());
        let store = &next.args.provider_store;
        assert!(store.agent_launch_owner("fixture").unwrap().unwrap().exited);
        assert!(matches!(
            next.advance_session_agent("fixture".into(), "gap".into(), from.clone(), to.clone())
                .await
                .unwrap(),
            Outcome::Refused { .. }
        ));
        // A fresh launch of this broker, reaped with its owner exited, is no
        // proof for the predecessor era.
        let exit = next
            .launch_worker_process(
                &declaration(&from),
                tokio::process::Command::new("true"),
                None,
                None,
                None,
            )
            .await
            .unwrap();
        let _ = exit.await;
        wait_until(|| !next.direct_worker_pids.lock().contains_key("fixture")).await;
        let owner = store.agent_launch_owner("fixture").unwrap().unwrap();
        assert!(owner.exited && owner.pid.is_some() && owner.epoch != "before-rollback");
        assert!(matches!(
            next.advance_session_agent("fixture".into(), "fresh".into(), from.clone(), to.clone())
                .await
                .unwrap(),
            Outcome::Refused { .. }
        ));
        // The predecessor-era worker reconnects and is adopted before it exits.
        let pid = legacy.id().unwrap();
        next.adopt_agent_registration("fixture", "after-rollback", Some(pid))
            .await
            .unwrap();
        legacy.kill().await.unwrap();
        assert!(
            super::super::wait_for_direct_worker_exit(
                &next.direct_worker_pids,
                "fixture",
                pid,
                Duration::from_secs(2)
            )
            .await
        );
        // Adoption bound that one peer; another unrecorded worker still blocks.
        assert!(matches!(
            next.advance_session_agent("fixture".into(), "stray".into(), from.clone(), to.clone())
                .await
                .unwrap(),
            Outcome::Refused { .. }
        ));
        stray.kill().await.unwrap();
        assert!(matches!(
            next.advance_session_agent("fixture".into(), "safe".into(), from, to)
                .await
                .unwrap(),
            Outcome::Advanced { .. }
        ));
    }

    async fn attach_live_direct(
        broker: &Arc<Broker>,
        child: &tokio::process::Child,
    ) -> mpsc::UnboundedReceiver<crate::runtime_wire::Frame> {
        broker
            .adopt_agent_registration("fixture", "reconnected", child.id())
            .await
            .unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "fixture".into(),
                epoch: "reconnected".into(),
                generation: "fixture".into(),
                executable: None,
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .unwrap();
        broker
            .workers
            .lock()
            .get_mut("fixture")
            .unwrap()
            .snapshot
            .state = crate::runtime_wire::WorkerState::Running;
        rx
    }

    #[tokio::test]
    async fn racing_direct_ensure_accepts_reconnect_before_wait_and_at_spawn_boundary() {
        for late in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let broker = broker(root.path());
            let session = declaration(&agent(1, Default::default()));
            let mut child = test_direct_child();
            let pid = child.id().unwrap();
            if late {
                // The Ensure has already observed no predecessor; the
                // reconnect registers before its final launch/spawn lock.
                broker.await_previous_direct_worker(&session).await.unwrap();
            }
            let _rx = attach_live_direct(&broker, &child).await;
            broker.launching.lock().insert("fixture".into());
            if late {
                let error = broker
                    .launch_worker_process(
                        &session,
                        tokio::process::Command::new("/bin/false"),
                        None,
                        None,
                        None,
                    )
                    .await
                    .unwrap_err();
                assert!(!super::super::worker_generation_failure_allows_fallback(
                    &error
                ));
                broker
                    .settle_direct_launch_result("fixture", Err(error))
                    .await
                    .unwrap();
            } else {
                // Exercise the actual Ensure launch pipeline with fallback
                // available, not just the predicate.
                *broker.previous_generation.lock() = Some("old".into());
                broker.spawn_with_fallback(session, None).await.unwrap();
            }
            broker.finish_launch("fixture", true);
            assert!(!broker.launching.lock().contains("fixture"));
            assert!(broker.unhealthy_generations.lock().is_empty());
            assert!(broker.startup_failures.lock().is_empty());
            assert_eq!(
                broker.workers.lock()["fixture"].snapshot.state,
                crate::runtime_wire::WorkerState::Running
            );
            assert!(super::super::direct_worker_group_exists(pid));
            child.kill().await.unwrap();
        }
    }

    #[tokio::test]
    async fn unchanged_direct_owner_reconnect_does_not_require_a_journal_write() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let mut child = test_direct_child();
        broker
            .adopt_agent_registration("fixture", "owner", child.id())
            .await
            .unwrap();
        let store = &broker.args.provider_store;
        store.fail_next_agent_owner_write("fixture");
        broker
            .adopt_agent_registration("fixture", "owner", child.id())
            .await
            .unwrap();
        // The failure is still armed: reconnect did not attempt a write.
        let owner = store.agent_launch_owner("fixture").unwrap().unwrap();
        assert!(store.persist_agent_launch_owner(&owner).is_err());
        child.kill().await.unwrap();
    }

    #[tokio::test]
    async fn adopted_direct_exit_retries_transient_read_and_releases_gone_group() {
        for changed in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let broker = broker(root.path());
            let mut child = test_direct_child();
            let pid = child.id().unwrap();
            broker
                .adopt_agent_registration("fixture", "owner", Some(pid))
                .await
                .unwrap();
            let store = &broker.args.provider_store;
            if changed {
                let mut newer = store.agent_launch_owner("fixture").unwrap().unwrap();
                newer.epoch = "other-owner".into();
                store.persist_agent_launch_owner(&newer).unwrap();
            }
            store.fail_next_agent_owner_read("fixture");
            child.kill().await.unwrap();
            assert!(
                super::super::wait_for_direct_worker_exit(
                    &broker.direct_worker_pids,
                    "fixture",
                    pid,
                    Duration::from_secs(2)
                )
                .await
            );
            let owner = store.agent_launch_owner("fixture").unwrap().unwrap();
            if changed {
                assert_eq!(owner.epoch, "other-owner");
                assert!(!owner.exited);
            } else {
                assert!(owner.exited);
            }
        }
    }

    #[tokio::test]
    async fn adopted_direct_peer_disconnect_is_stopped_and_reconciled_before_replacement() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let child = test_direct_child();
        let pid = child.id().unwrap();
        broker
            .adopt_agent_registration("fixture", "adopted", Some(pid))
            .await
            .unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        broker
            .register_worker(WorkerRegistration {
                session_id: "fixture".into(),
                epoch: "adopted".into(),
                generation: "fixture".into(),
                executable: None,
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .unwrap();
        broker.remove_worker("fixture", 1).unwrap();
        let mut child = child;
        let wait = tokio::spawn(async move { child.wait().await.unwrap() });
        let session = declaration(&agent(1, Default::default()));
        broker.await_previous_direct_worker(&session).await.unwrap();
        wait.await.unwrap();
        assert!(!broker.direct_worker_pids.lock().contains_key("fixture"));
        assert!(
            broker
                .args
                .provider_store
                .agent_launch_owner("fixture")
                .unwrap()
                .unwrap()
                .exited
        );
        assert!(!super::super::direct_worker_group_exists(pid));
    }

    #[tokio::test]
    async fn exhausted_abort_reconfirms_sync_after_rename_failure() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let key = SessionAgentKey::new("fixture", 1);
        let mut journal = Journal::empty("fixture".into());
        journal.aborted = (0..4096).map(|i| format!("op-{i}")).collect();
        first.args.provider_store.fail_next_agent_journal_sync();
        assert!(
            first
                .args
                .provider_store
                .persist_session_agent_journal(&key, &journal)
                .is_err()
        );
        drop(first);
        let second = broker(root.path());
        second.args.provider_store.fail_next_agent_journal_sync();
        assert!(
            second
                .abort_session_agent_advance("fixture".into(), "late".into())
                .await
                .is_err()
        );
        assert_eq!(
            second
                .abort_session_agent_advance("fixture".into(), "late".into())
                .await
                .unwrap(),
            Outcome::Aborted
        );
        assert_eq!(
            second
                .args
                .provider_store
                .session_agent_journal(&key)
                .unwrap(),
            journal
        );
    }

    #[tokio::test]
    async fn removed_worker_cannot_forward_snapshot_through_replacement() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let register = |epoch: &str, connection_id| {
            let (tx, _rx) = mpsc::unbounded_channel();
            broker
                .register_worker(WorkerRegistration {
                    session_id: "fixture".into(),
                    epoch: epoch.into(),
                    generation: "fixture".into(),
                    executable: None,
                    fallback_for: None,
                    connection_id,
                    tx,
                })
                .unwrap();
        };
        register("old", 1);
        assert!(
            broker
                .admitted_snapshot_for_peer("fixture", 1, "old")
                .is_some()
        );
        broker.remove_worker("fixture", 1).unwrap();
        register("new", 2);
        assert!(
            broker
                .admitted_snapshot_for_peer("fixture", 1, "old")
                .is_none()
        );
        assert!(
            broker
                .admitted_snapshot_for_peer("fixture", 2, "new")
                .is_some()
        );
    }

    #[tokio::test]
    async fn exhausted_agent_journal_is_a_durable_terminal_refusal_fence() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let key = SessionAgentKey::new("fixture", 1);
        let mut journal = Journal::empty("fixture".into());
        journal.aborted = (0..4096).map(|i| format!("op-{i}")).collect();
        first
            .args
            .provider_store
            .persist_session_agent_journal(&key, &journal)
            .unwrap();
        let from = agent(1, Default::default());
        let to = agent(2, Default::default());
        assert!(matches!(
            advance(&first, "late", from.clone(), to.clone()).await,
            Outcome::Refused {
                pre_effect: true,
                ..
            }
        ));
        assert_eq!(
            first
                .abort_session_agent_advance("fixture".into(), "late".into())
                .await
                .unwrap(),
            Outcome::Aborted
        );
        drop(first);
        let next = broker(root.path());
        assert!(matches!(
            advance(&next, "late", from, to).await,
            Outcome::Refused {
                pre_effect: true,
                ..
            }
        ));
        assert_eq!(
            next.args
                .provider_store
                .session_agent_journal(&key)
                .unwrap(),
            journal
        );
    }

    #[tokio::test]
    async fn recovery_rejects_retired_declaration_before_reset_or_ack() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let first = agent(1, Default::default());
        let mut second = first.clone();
        second.agent_no = 2;
        assert!(matches!(
            advance(&broker, "op", first.clone(), second).await,
            Outcome::Advanced { .. }
        ));
        assert!(
            broker
                .claim_current_reset_worker(&declaration(&first), "late-admission", false, false)
                .await
                .is_none()
        );
        // Exercise the reset entry point used by recovery, before it can claim
        // any admission, rotate incarnation or cancel the successor.
        broker
            .reset_session_inner(declaration(&first), None, "late-reset".into(), false)
            .await;
        assert!(!broker.cancelled_sessions.lock().contains("fixture"));
        assert!(!broker.resetting_sessions.lock().contains_key("fixture"));
        assert!(!broker.launching.lock().contains("fixture"));
    }

    #[tokio::test]
    async fn first_advance_creates_the_journal_and_abort_without_journal_writes_only_a_tombstone() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let store = &broker.args.provider_store;
        let key = SessionAgentKey::new("fixture", 1);
        assert!(!store.session_agents_root().exists());
        assert_eq!(
            broker
                .abort_session_agent_advance("fixture".into(), "aborted".into())
                .await
                .unwrap(),
            Outcome::Aborted
        );
        let journal = store.session_agent_journal(&key).unwrap();
        assert_eq!(journal.current, None);
        assert_eq!(journal.last, None);
        assert_eq!(journal.aborted, ["aborted"]);
        let from = agent(1, ProviderAccountId::default());
        let to = agent(2, ProviderAccountId::default());
        assert!(
            matches!(advance(&broker, "fresh", from.clone(), to.clone()).await, Outcome::Advanced { receipt } if receipt.from == from && receipt.to == to && receipt.from_exit.complete())
        );
        assert_eq!(store.session_agent_journal(&key).unwrap().current, Some(to));
    }

    #[tokio::test]
    async fn abort_tombstone_refuses_a_late_advance_from_an_old_connection() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        assert_eq!(
            first
                .abort_session_agent_advance("fixture".into(), "late".into())
                .await
                .unwrap(),
            Outcome::Aborted
        );
        drop(first);
        let second = broker(root.path());
        assert!(matches!(
            advance(
                &second,
                "late",
                agent(1, Default::default()),
                agent(2, Default::default())
            )
            .await,
            Outcome::Refused {
                pre_effect: true,
                ..
            }
        ));
        assert_eq!(
            second
                .args
                .provider_store
                .current_agent_key("fixture")
                .unwrap()
                .agent_no(),
            1
        );
    }

    #[tokio::test]
    async fn advance_requires_exited_tree_is_idempotent_and_survives_restart() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let (tx, _rx) = mpsc::unbounded_channel();
        first
            .register_worker(WorkerRegistration {
                session_id: "fixture".into(),
                epoch: "worker".into(),
                generation: "fixture".into(),
                executable: None,
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .unwrap();
        let from = agent(1, Default::default());
        let to = agent(2, Default::default());
        assert!(matches!(
            advance(&first, "op", from.clone(), to.clone()).await,
            Outcome::Refused {
                pre_effect: true,
                ..
            }
        ));
        first.remove_worker("fixture", 1).unwrap();
        let advanced = advance(&first, "op", from.clone(), to.clone()).await;
        assert!(matches!(advanced, Outcome::Advanced { .. }));
        drop(first);
        let second = broker(root.path());
        assert_eq!(
            advance(&second, "op", from.clone(), to.clone()).await,
            advanced
        );
        assert!(matches!(
            second
                .abort_session_agent_advance("fixture".into(), "op".into())
                .await
                .unwrap(),
            Outcome::AlreadyAdvanced { .. }
        ));
        assert!(matches!(
            advance(&second, "back", to.clone(), from.clone()).await,
            Outcome::Advanced { .. }
        ));
        assert!(matches!(
            advance(&second, "op", from, to).await,
            Outcome::Conflict { .. }
        ));
    }

    #[tokio::test]
    async fn advance_refuses_an_unsettled_stop_and_records_exit_evidence() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let account = named();
        let store = &broker.args.provider_store;
        store.stop_account_session("fixture", &account).unwrap();
        let from = agent(1, account.clone());
        let to = agent(2, Default::default());
        assert!(matches!(
            advance(&broker, "op", from.clone(), to.clone()).await,
            Outcome::Refused {
                pre_effect: true,
                ..
            }
        ));
        store
            .fence_unlaunched_account_session("fixture", &account)
            .unwrap();
        assert!(
            matches!(advance(&broker, "op", from, to).await, Outcome::Advanced { receipt } if receipt.from_exit.complete())
        );
        assert!(
            store
                .session_agent_journal(&SessionAgentKey::new("fixture", 1))
                .unwrap()
                .last
                .unwrap()
                .from_exit
                .complete()
        );
    }

    async fn advanced_with_legacy_stop(broker: &Arc<Broker>) -> ProviderAccountId {
        let account = named();
        broker
            .args
            .provider_store
            .fence_unlaunched_account_session("fixture", &account)
            .unwrap();
        assert!(matches!(
            advance(
                broker,
                "op",
                agent(1, account.clone()),
                agent(2, Default::default())
            )
            .await,
            Outcome::Advanced { .. }
        ));
        account
    }

    #[tokio::test]
    async fn stop_naming_a_non_current_agent_is_refused_without_effect() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let old = advanced_with_legacy_stop(&broker).await;
        let before = broker.args.provider_store.account_stops().unwrap();
        broker
            .quiesce_account_session_for_agent("fixture".into(), "late-stop".into(), old, Some(1))
            .await;
        assert!(!broker.cancelled_sessions.lock().contains("fixture"));
        assert!(!broker.account_quiesced_sessions.lock().contains("fixture"));
        assert_eq!(broker.args.provider_store.account_stops().unwrap(), before);
    }

    #[tokio::test]
    async fn startup_recovery_ignores_a_retired_agents_legacy_stop_marker() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        advanced_with_legacy_stop(&first).await;
        drop(first);
        let second = broker(root.path());
        let markers = second.args.provider_store.account_stops().unwrap();
        assert_eq!(markers.len(), 1);
        recover_account_stops_with(second.clone(), markers, |_| async {
            panic!("retired stop must never recycle the current agent")
        })
        .await;
        assert!(!second.cancelled_sessions.lock().contains("fixture"));
    }

    #[tokio::test]
    async fn agent_journals_survive_delete_session_during_revocation() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        advanced_with_legacy_stop(&broker).await;
        let store = &broker.args.provider_store;
        let key = SessionAgentKey::new("fixture", 1);
        let journal = store.session_agent_journal(&key).unwrap();
        let exits = store.account_worker_exit(&key).unwrap();
        let stops = store.account_stops().unwrap();
        broker
            .handle_owner_stop("fixture".into(), "delete".into())
            .await;
        assert_eq!(store.session_agent_journal(&key).unwrap(), journal);
        assert_eq!(store.account_worker_exit(&key).unwrap(), exits);
        assert_eq!(store.account_stops().unwrap(), stops);
    }

    fn declaration(agent: &AgentRef) -> StartSession {
        serde_json::from_value(serde_json::json!({
            "agent_no": agent.agent_no, "session_id": "fixture",
            "provider": agent.provider, "provider_account_id": agent.provider_account_id,
            "cwd": "/tmp", "generation": "fixture",
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn declare_refuses_agent_identity_change_without_advance() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let first = agent(1, Default::default());
        let second = agent(2, Default::default());
        assert!(
            broker
                .verify_agent_declaration(&mut declaration(&second))
                .is_err()
        );
        assert!(matches!(
            advance(&broker, "op", first.clone(), second.clone()).await,
            Outcome::Advanced { .. }
        ));
        assert!(
            broker
                .verify_agent_declaration(&mut declaration(&first))
                .is_err()
        );
        let mut legacy = declaration(&second);
        legacy.agent_no = None;
        assert!(broker.verify_agent_declaration(&mut legacy).is_err());
    }

    #[tokio::test]
    async fn advance_after_an_in_place_auth_transition_matches_the_current_agent() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let first = agent(1, Default::default());
        let second = agent(2, named());
        assert!(matches!(
            advance(&broker, "op", first.clone(), second.clone()).await,
            Outcome::Advanced { .. }
        ));
        let mut declaration = declaration(&second);
        declaration.provider_auth_generation = Some(7);
        broker.verify_agent_declaration(&mut declaration).unwrap();
        declaration.provider_auth_generation = Some(8);
        broker.verify_agent_declaration(&mut declaration).unwrap();
        assert!(matches!(
            advance(&broker, "back", second, first).await,
            Outcome::Advanced { .. }
        ));
    }

    use super::super::direct_era::{
        self, Decision, ProcessEntry, ProcessTable, classify, socket_identity,
        unowned_worker_sessions,
    };
    use crate::machine_plugins::session_agents::{DirectCustody, EraFence, SocketIdentity};
    use std::ffi::OsString;

    /// An injected process table. Arguments of a PID absent from `arguments`
    /// are unreadable; `alive` defaults to live.
    #[derive(Default)]
    struct FakeTable {
        unavailable: bool,
        limit: usize,
        entries: parking_lot::Mutex<Vec<(u32, Option<Vec<u8>>)>>,
        arguments: parking_lot::Mutex<HashMap<u32, Vec<OsString>>>,
        gone: parking_lot::Mutex<std::collections::HashSet<u32>>,
        read: parking_lot::Mutex<Vec<u32>>,
        scans: std::sync::atomic::AtomicUsize,
    }

    use std::collections::HashMap;

    impl FakeTable {
        fn new(limit: usize) -> Arc<Self> {
            Arc::new(Self {
                limit,
                ..Self::default()
            })
        }

        /// `command`: `None` is an unreadable command name.
        fn process(&self, pid: u32, command: Option<&str>, arguments: Option<&[&str]>) {
            self.entries
                .lock()
                .push((pid, command.map(|name| name.as_bytes().to_vec())));
            if let Some(arguments) = arguments {
                self.arguments
                    .lock()
                    .insert(pid, arguments.iter().map(OsString::from).collect());
            }
        }

        fn worker(&self, pid: u32, socket: &Path, session: &str) {
            let socket = socket.to_str().unwrap();
            self.process(
                pid,
                Some(&"cowboy-acp-worker"[..self.limit]),
                Some(&[
                    "/bin/sh",
                    "worker",
                    "--socket",
                    socket,
                    "--session-id",
                    session,
                ]),
            );
        }

        fn clear(&self) {
            self.entries.lock().clear();
        }
    }

    impl ProcessTable for FakeTable {
        fn processes(&self) -> std::io::Result<Vec<ProcessEntry>> {
            self.scans.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.unavailable {
                return Err(std::io::Error::other("no process table"));
            }
            Ok(self
                .entries
                .lock()
                .iter()
                .map(|(pid, command)| ProcessEntry {
                    pid: *pid,
                    command: command
                        .clone()
                        .map(Some)
                        .ok_or_else(|| std::io::Error::other("command name unreadable")),
                })
                .collect())
        }

        fn arguments(&self, pid: u32) -> std::io::Result<Option<Vec<OsString>>> {
            self.read.lock().push(pid);
            self.arguments
                .lock()
                .get(&pid)
                .cloned()
                .map(Some)
                .ok_or_else(|| std::io::Error::from_raw_os_error(libc::EINVAL))
        }

        fn alive(&self, pid: u32) -> std::io::Result<bool> {
            Ok(!self.gone.lock().contains(&pid))
        }

        fn command_name_limit(&self) -> usize {
            self.limit
        }
    }

    fn bind(path: &Path) -> std::os::unix::net::UnixListener {
        let _ = std::fs::remove_file(path);
        std::os::unix::net::UnixListener::bind(path).unwrap()
    }

    fn custody(broker: &Broker) -> DirectCustody {
        broker
            .args
            .provider_store
            .direct_custody()
            .unwrap()
            .unwrap()
    }

    fn restart(root: &Path) -> Arc<Broker> {
        let broker = broker(root);
        let established = broker.establish_direct_custody(false);
        // A socket file keeps its inode after its listener closes.
        drop(bind(&broker.args.socket));
        broker.complete_direct_custody(established);
        broker
    }

    #[tokio::test]
    async fn direct_custody_break_raises_a_durable_era_fence() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let socket = first.args.socket.clone();
        // A missing record raises the fence before the old socket is replaced.
        let _stale = bind(&socket);
        let stale = socket_identity(&socket).unwrap();
        assert!(first.establish_direct_custody(false));
        assert_eq!(socket_identity(&socket).unwrap(), stale);
        let persisted = custody(&first);
        assert_eq!(persisted.socket, None);
        assert_eq!(
            persisted.fence,
            Some(EraFence {
                era: 1,
                boot: crate::boot_identity::current().unwrap()
            })
        );
        assert!(first.era_fence_raised());
        let _bound = bind(&socket);
        first.complete_direct_custody(true);
        assert_eq!(custody(&first).socket, socket_identity(&socket).unwrap());
        assert_eq!(custody(&first).era, 1);
        drop(first);
        // Continuous custody carries the raised fence forward.
        let second = broker(root.path());
        assert!(second.establish_direct_custody(false));
        assert!(second.era_fence_raised());
        assert_eq!(custody(&second).era, 1);
        let _rebound = bind(&socket);
        second.complete_direct_custody(true);
        assert!(custody(&second).fence.is_some());
        drop(second);
        // Another binder replaced the socket on this boot: a new era.
        let _other = bind(&socket);
        let replaced = socket_identity(&socket).unwrap();
        let third = broker(root.path());
        assert!(third.establish_direct_custody(false));
        assert_eq!(socket_identity(&socket).unwrap(), replaced);
        assert!(third.era_fence_raised());
        let persisted = custody(&third);
        assert_eq!((persisted.era, persisted.socket), (2, None));
        assert_eq!(persisted.fence.unwrap().era, 2);
    }

    #[tokio::test]
    async fn boot_change_clears_the_fence_only_for_an_absent_or_recorded_socket() {
        let now = uuid::Uuid::new_v4();
        let before = uuid::Uuid::new_v4();
        let recorded = SocketIdentity {
            dev: 1,
            ino: 2,
            ctime_ns: 3,
        };
        let other = SocketIdentity { ino: 4, ..recorded };
        let record = |boot| DirectCustody {
            schema: 1,
            boot,
            socket: Some(recorded),
            era: 5,
            fence: Some(EraFence {
                era: 5,
                boot: Some(before),
            }),
        };
        let changed = record(Some(before));
        for (socket, expected) in [
            (Ok(None), Decision::BootChanged),
            (Ok(Some(recorded)), Decision::BootChanged),
            (Ok(Some(other)), Decision::Broken),
            (Err(std::io::Error::other("stat failed")), Decision::Broken),
        ] {
            assert_eq!(
                classify(Some(&changed), Some(now), &socket, false),
                expected
            );
        }
        let socket = Ok(Some(recorded));
        assert_eq!(
            classify(Some(&changed), None, &socket, false),
            Decision::Broken
        );
        assert_eq!(
            classify(Some(&record(None)), Some(now), &socket, false),
            Decision::Broken
        );
        assert_eq!(
            classify(Some(&record(Some(now))), Some(now), &socket, false),
            Decision::Continuous
        );
        let cleared = direct_era::next_record(Some(&changed), Decision::BootChanged, Some(now));
        assert_eq!(
            (cleared.fence, cleared.era, cleared.boot),
            (None, 5, Some(now))
        );

        // End to end: an absent path and the recorded socket clear the fence
        // after a boot change; any other socket raises a new era.
        for case in ["absent", "recorded", "other"] {
            let root = tempfile::tempdir().unwrap();
            let broker = broker(root.path());
            let socket = broker.args.socket.clone();
            let _listener = bind(&socket);
            let identity = socket_identity(&socket).unwrap().unwrap();
            let mut stored = record(Some(before));
            stored.socket = Some(if case == "other" { other } else { identity });
            broker
                .args
                .provider_store
                .persist_direct_custody(&stored)
                .unwrap();
            if case == "absent" {
                std::fs::remove_file(&socket).unwrap();
            }
            assert!(broker.establish_direct_custody(false));
            assert_eq!(broker.era_fence_raised(), case == "other", "{case}");
            assert_eq!(custody(&broker).fence.is_some(), case == "other", "{case}");
        }
    }

    #[tokio::test]
    async fn inherited_listener_breaks_custody_and_fence_starts_raised() {
        let root = tempfile::tempdir().unwrap();
        let fresh = broker(root.path());
        // Raised from construction: nothing is cleared before the check.
        assert!(fresh.era_fence_raised());
        let table = Arc::new(FakeTable {
            unavailable: true,
            ..FakeTable::default()
        });
        fresh.set_process_table_for_test(table.clone());
        assert!(matches!(
            fresh
                .advance_session_agent(
                    "fixture".into(),
                    "early".into(),
                    agent(1, Default::default()),
                    agent(2, Default::default())
                )
                .await
                .unwrap(),
            Outcome::Refused { .. }
        ));
        assert_eq!(table.scans.load(std::sync::atomic::Ordering::SeqCst), 1);
        drop(fresh);
        let continuous = restart(root.path());
        continuous.set_process_table_for_test(FakeTable::new(15));
        continuous.prove_direct_era("fixture").unwrap();
        assert!(!continuous.era_fence_raised());
        drop(continuous);
        // systemd owns an inherited inode; it witnesses no other broker.
        let inherited = broker(root.path());
        assert!(!inherited.establish_direct_custody(true));
        assert!(inherited.era_fence_raised());
        let persisted = custody(&inherited);
        assert_eq!(persisted.socket, None);
        assert!(persisted.fence.is_some());
        drop(inherited);
        let after = broker(root.path());
        assert!(after.establish_direct_custody(false));
        assert!(after.era_fence_raised());
    }

    #[test]
    fn era_proof_filters_by_command_name_and_fails_closed_only_on_live_unreadable_candidates() {
        let socket = Path::new("/run/cowboy/broker.sock");
        let names: Vec<Vec<u8>> = ["cowboy-acp-worker", "matrix-acp-worker", "false"]
            .iter()
            .map(|name| name.as_bytes().to_vec())
            .collect();
        let owned = HashMap::from([("owned".to_owned(), 30)]);
        let scan = |table: &FakeTable| unowned_worker_sessions(table, &names, socket, &owned);
        let table = FakeTable::new(15);
        // A non-worker with unreadable arguments is never read.
        table.process(10, Some("protected"), None);
        // Another socket, another Machine's session: not this identity.
        table.process(
            11,
            Some("cowboy-acp-work"),
            Some(&["w", "--socket", "/other.sock", "--session-id", "fixture"]),
        );
        table.worker(12, socket, "elsewhere");
        table.worker(30, socket, "owned");
        let unowned = scan(&table).unwrap();
        assert_eq!(
            unowned.into_iter().collect::<Vec<_>>(),
            vec!["elsewhere".to_owned()]
        );
        assert!(!table.read.lock().contains(&10));
        // The owned PID does not block, but the same session under another
        // PID does.
        table.worker(31, socket, "owned");
        assert!(scan(&table).unwrap().contains("owned"));
        table.clear();
        // A live process with an unreadable command name blocks; a vanished
        // one is skipped.
        table.process(40, None, None);
        assert!(scan(&table).is_err());
        table.gone.lock().insert(40);
        assert!(scan(&table).unwrap().is_empty());
        // A candidate with unreadable arguments blocks while alive, and is
        // skipped once the liveness probe reports ESRCH (macOS EINVAL race).
        table.process(41, Some("matrix-acp-work"), None);
        assert!(scan(&table).is_err());
        table.gone.lock().insert(41);
        assert!(scan(&table).unwrap().is_empty());
        // Command names truncated to the observable platform length (Linux
        // 15 bytes, macOS `MAXCOMLEN - 1` = 15) match the 17-byte worker
        // basenames; an observed name longer than the limit never misses.
        for (limit, command, matches) in [
            (15, "cowboy-acp-work", true),
            (15, "matrix-acp-work", true),
            (15, "cowboy-acp-worker", true),
            (15, "cowboy-acp-wor", false),
            (14, "cowboy-acp-work", true),
            (16, "cowboy-acp-work", false),
        ] {
            let table = FakeTable::new(limit);
            table.process(
                50,
                Some(command),
                Some(&[
                    "w",
                    "--socket",
                    "/run/cowboy/broker.sock",
                    "--session-id",
                    "s",
                ]),
            );
            assert_eq!(scan(&table).unwrap().contains("s"), matches, "{command}");
        }
        assert_eq!(direct_era::command_name(b"false", 15), b"false");
        let table = Arc::new(FakeTable {
            unavailable: true,
            ..FakeTable::default()
        });
        assert!(scan(&table).is_err());
    }

    #[tokio::test]
    async fn settled_exit_receipt_stays_authoritative_and_unreceipted_sources_need_the_era_proof() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let table = FakeTable::new(15);
        broker.set_process_table_for_test(table.clone());
        let store = &broker.args.provider_store;
        let socket = broker.args.socket.clone();
        let advance = |session: &'static str, from: AgentRef| {
            let broker = Arc::clone(&broker);
            async move {
                let mut to = from.clone();
                to.agent_no = 2;
                broker
                    .advance_session_agent(session.into(), "op".into(), from, to)
                    .await
                    .unwrap()
            }
        };
        for (pid, session) in [(61, "settled"), (62, "never-launched"), (63, "default")] {
            table.worker(pid, &socket, session);
        }
        // A settled receipt for the source's account is the exact proof.
        let account = named();
        store
            .fence_unlaunched_account_session("settled", &account)
            .unwrap();
        assert!(matches!(
            advance("settled", agent(1, account)).await,
            Outcome::Advanced { .. }
        ));
        assert!(broker.era_fence_raised());
        let never = agent(1, named());
        let default = agent(1, Default::default());
        assert!(matches!(
            advance("never-launched", never.clone()).await,
            Outcome::Refused { .. }
        ));
        assert!(matches!(
            advance("default", default.clone()).await,
            Outcome::Refused { .. }
        ));
        table.clear();
        assert!(matches!(
            advance("never-launched", never).await,
            Outcome::Advanced { .. }
        ));
        assert!(matches!(
            advance("default", default).await,
            Outcome::Advanced { .. }
        ));
    }

    #[tokio::test]
    async fn machine_wide_era_proof_clears_the_fence_across_restart() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        assert!(first.establish_direct_custody(false));
        // Advances may run once durable state attaches, before the new
        // socket identity is recorded.
        drop(bind(&first.args.socket));
        assert!(first.era_fence_raised());
        let table = FakeTable::new(15);
        first.set_process_table_for_test(table.clone());
        // An unowned worker of another session keeps the Machine-wide fence.
        table.worker(70, &first.args.socket, "other");
        assert!(matches!(
            first
                .advance_session_agent(
                    "fixture".into(),
                    "op".into(),
                    agent(1, Default::default()),
                    agent(2, Default::default())
                )
                .await
                .unwrap(),
            Outcome::Advanced { .. }
        ));
        assert!(first.era_fence_raised());
        assert!(custody(&first).fence.is_some());
        table.clear();
        first.prove_direct_era("other").unwrap();
        assert!(!first.era_fence_raised());
        assert_eq!(custody(&first).fence, None);
        first.complete_direct_custody(true);
        let recorded = custody(&first);
        assert_eq!(recorded.fence, None);
        assert_eq!(
            recorded.socket,
            socket_identity(&first.args.socket).unwrap()
        );
        drop(first);
        let second = broker(root.path());
        assert!(second.establish_direct_custody(false));
        assert!(!second.era_fence_raised());
        let unused = FakeTable::new(15);
        second.set_process_table_for_test(unused.clone());
        assert!(matches!(
            second
                .advance_session_agent(
                    "other".into(),
                    "op".into(),
                    agent(1, Default::default()),
                    agent(2, Default::default())
                )
                .await
                .unwrap(),
            Outcome::Advanced { .. }
        ));
        assert_eq!(unused.scans.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn custody_write_failure_starts_the_broker_with_a_raised_fence() {
        let root = tempfile::tempdir().unwrap();
        let first = restart(root.path());
        let socket = first.args.socket.clone();
        first.set_process_table_for_test(FakeTable::new(15));
        first.prove_direct_era("fixture").unwrap();
        let before = custody(&first);
        assert_eq!(before.fence, None);
        drop(first);
        // Another binder breaks custody; the fence write then fails.
        let _other = bind(&socket);
        let next = broker(root.path());
        next.args.provider_store.fail_next_direct_custody_write();
        assert!(!next.establish_direct_custody(false));
        assert!(next.era_fence_raised());
        let _bound = bind(&socket);
        next.complete_direct_custody(false);
        assert_eq!(custody(&next), before);
        // Without durable custody a proof never lowers the in-memory fence.
        next.set_process_table_for_test(FakeTable::new(15));
        next.prove_direct_era("fixture").unwrap();
        assert!(next.era_fence_raised());
        drop(next);
        // The unadvanced identity is a mismatch at the next start.
        let after = broker(root.path());
        assert!(after.establish_direct_custody(false));
        assert!(after.era_fence_raised());
    }

    /// A named-account Direct launch journaled with containment and a
    /// launch owner, as a broker that later restarted left it.
    struct Contained {
        guard: crate::cgroup::Containment,
        child: tokio::process::Child,
        launch: StartSession,
        launch_id: Option<uuid::Uuid>,
    }

    fn named_launch(account: &ProviderAccountId, agent_no: u32) -> StartSession {
        let mut launch = declaration(&agent(agent_no, account.clone()));
        launch.provider = "claude-code".into();
        launch.provider_version = "fixture".into();
        launch.provider_generation_digest = "digest".into();
        launch.provider_auth_generation = Some(1);
        launch
    }

    /// `None` where no delegated writable cgroup v2 is available: the
    /// containment tests are skipped there, as the existing ones are.
    fn contained(
        broker: &Broker,
        launch: StartSession,
        script: &str,
        inside: bool,
        receipt: bool,
    ) -> Option<Contained> {
        let mut command = tokio::process::Command::new("sh");
        command
            .args(["-c", script])
            .kill_on_drop(true)
            .process_group(0);
        let mut unused = tokio::process::Command::new("true");
        let guard = match crate::cgroup::Containment::prepare(if inside {
            &mut command
        } else {
            &mut unused
        }) {
            Ok(guard) => guard,
            Err(error) => {
                eprintln!("skipping: delegated writable cgroup v2 unavailable: {error}");
                return None;
            }
        };
        let store = &broker.args.provider_store;
        let launch_id = receipt.then(|| {
            store
                .begin_contained_account_worker(&launch, Some(guard.identity()))
                .unwrap()
        });
        let child = command.spawn().unwrap();
        store
            .persist_agent_launch_owner(&crate::machine_plugins::session_agents::LaunchOwner {
                session_id: "fixture".into(),
                agent_no: launch.agent_key().agent_no(),
                epoch: "contained".into(),
                direct: true,
                boot: crate::boot_identity::current().unwrap(),
                pid: child.id(),
                exited: false,
            })
            .unwrap();
        Some(Contained {
            guard,
            child,
            launch,
            launch_id,
        })
    }

    fn settlement_bound(broker: &Broker) -> bool {
        broker
            .direct_eras
            .settlements
            .lock()
            .get("fixture")
            .is_some_and(|(_, slot)| slot.lock().is_some())
    }

    fn receipt_settled(broker: &Broker, key: &SessionAgentKey) -> bool {
        broker
            .args
            .provider_store
            .account_worker_exit(key)
            .unwrap()
            .unwrap()
            .tree_exited
    }

    #[tokio::test]
    async fn adopted_named_direct_exit_settles_exact_containment_receipt() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let launch = named_launch(&named(), 1);
        let Some(Contained {
            guard,
            mut child,
            launch,
            launch_id,
        }) = contained(&first, launch, "exec sleep 60", true, true)
        else {
            return;
        };
        drop(first);
        let next = broker(root.path());
        next.adopt_agent_registration("fixture", "contained", child.id())
            .await
            .unwrap();
        assert!(settlement_bound(&next));
        child.kill().await.unwrap();
        let key = launch.agent_key();
        wait_until(|| receipt_settled(&next, &key)).await;
        wait_until(|| !next.direct_worker_pids.lock().contains_key("fixture")).await;
        let store = &next.args.provider_store;
        assert_eq!(
            Some(store.account_worker_exit(&key).unwrap().unwrap().launch),
            launch_id
        );
        assert!(store.agent_launch_owner("fixture").unwrap().unwrap().exited);
        // The replacement passes the previous-exit check without a recycle.
        let mut command = tokio::process::Command::new("true");
        let replacement = crate::cgroup::Containment::prepare(&mut command).unwrap();
        store
            .begin_contained_account_worker(&launch, Some(replacement.identity()))
            .unwrap();
        drop((guard, replacement));
    }

    #[tokio::test]
    async fn adopted_named_direct_exit_with_live_descendant_stays_fenced_until_containment_stop() {
        for injected in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let first = broker(root.path());
            let script = if injected {
                "exec sleep 60"
            } else {
                "setsid sleep 60 & exec sleep 60"
            };
            let Some(Contained {
                guard,
                mut child,
                launch,
                ..
            }) = contained(&first, named_launch(&named(), 1), script, true, true)
            else {
                return;
            };
            drop(first);
            let next = broker(root.path());
            next.adopt_agent_registration("fixture", "contained", child.id())
                .await
                .unwrap();
            assert!(settlement_bound(&next));
            if injected {
                next.direct_eras
                    .fail_confirm
                    .lock()
                    .insert("fixture".into());
            } else {
                // Spawn returns at the shell's exec; wait for its fork.
                let procs = guard.identity().directory.join("cgroup.procs");
                wait_until(|| {
                    std::fs::read_to_string(&procs).is_ok_and(|procs| procs.lines().count() >= 2)
                })
                .await;
            }
            child.kill().await.unwrap();
            wait_until(|| !next.direct_worker_pids.lock().contains_key("fixture")).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let key = launch.agent_key();
            let store = &next.args.provider_store;
            assert!(!receipt_settled(&next, &key));
            assert!(!store.agent_launch_owner("fixture").unwrap().unwrap().exited);
            if !injected {
                // The descendant was never signalled.
                let procs =
                    std::fs::read_to_string(guard.identity().directory.join("cgroup.procs"))
                        .unwrap();
                assert!(!procs.trim().is_empty());
            }
            let mut command = tokio::process::Command::new("true");
            let replacement = crate::cgroup::Containment::prepare(&mut command).unwrap();
            assert!(
                store
                    .begin_contained_account_worker(&launch, Some(replacement.identity()))
                    .is_err()
            );
            next.clear_era_fence_for_test();
            assert!(matches!(
                next.advance_session_agent(
                    "fixture".into(),
                    "op".into(),
                    agent(1, launch.provider_account_id.clone()),
                    agent(2, Default::default())
                )
                .await
                .unwrap(),
                Outcome::Refused { .. }
            ));
            // The refused advance's own absence check may mark the owner
            // exited; restore it so only the observer can settle it. A changed
            // owner is not the observer's to settle.
            let mut owner = store.agent_launch_owner("fixture").unwrap().unwrap();
            owner.exited = false;
            if injected {
                owner.epoch = "changed".into();
            }
            store.persist_agent_launch_owner(&owner).unwrap();
            store
                .terminate_account_worker_tree("fixture")
                .await
                .unwrap();
            assert!(receipt_settled(&next, &key));
            wait_until(|| !next.direct_eras.settlements.lock().contains_key("fixture")).await;
            let owner = store.agent_launch_owner("fixture").unwrap().unwrap();
            assert_eq!(owner.exited, !injected);
            assert_eq!(owner.epoch == "changed", injected);
            drop((guard, replacement));
        }
    }

    #[tokio::test]
    async fn adopted_named_direct_without_matching_membership_binds_no_settlement() {
        let root = tempfile::tempdir().unwrap();
        let first = broker(root.path());
        let Some(Contained {
            guard,
            mut child,
            launch,
            ..
        }) = contained(
            &first,
            named_launch(&named(), 1),
            "exec sleep 60",
            false,
            true,
        )
        else {
            return;
        };
        drop(first);
        let next = broker(root.path());
        next.adopt_agent_registration("fixture", "contained", child.id())
            .await
            .unwrap();
        assert!(!settlement_bound(&next));
        let key = launch.agent_key();
        let before = next.args.provider_store.account_worker_exit(&key).unwrap();
        child.kill().await.unwrap();
        wait_until(|| !next.direct_worker_pids.lock().contains_key("fixture")).await;
        assert_eq!(
            next.args.provider_store.account_worker_exit(&key).unwrap(),
            before
        );
        assert!(!receipt_settled(&next, &key));
        drop(guard);
    }

    #[tokio::test]
    async fn adopted_binding_checks_recorded_and_unrecorded_agent_accounts() {
        for case in ["recorded-other", "default", "declared-other", "consistent"] {
            let root = tempfile::tempdir().unwrap();
            let first = broker(root.path());
            let account = named();
            let agent_no = if case == "recorded-other" {
                assert!(matches!(
                    advance(
                        &first,
                        "op",
                        agent(1, Default::default()),
                        agent(2, account.clone())
                    )
                    .await,
                    Outcome::Advanced { .. }
                ));
                2
            } else {
                1
            };
            let Some(Contained {
                guard,
                mut child,
                launch,
                ..
            }) = contained(
                &first,
                named_launch(&account, agent_no),
                "exec sleep 60",
                true,
                true,
            )
            else {
                return;
            };
            let store = &first.args.provider_store;
            match case {
                "recorded-other" => {
                    store.set_worker_exit_account_for_test(&launch.agent_key(), named());
                }
                "default" => {
                    store.set_worker_exit_account_for_test(&launch.agent_key(), Default::default())
                }
                _ => {}
            }
            drop(first);
            let next = broker(root.path());
            if case == "declared-other" {
                next.sessions
                    .lock()
                    .insert("fixture".into(), named_launch(&named(), 1));
            }
            next.adopt_agent_registration("fixture", "contained", child.id())
                .await
                .unwrap();
            assert_eq!(settlement_bound(&next), case == "consistent", "{case}");
            child.kill().await.unwrap();
            drop(guard);
        }
    }

    #[tokio::test]
    async fn reconnect_after_skipped_binding_fills_the_settlement_slot() {
        let root = tempfile::tempdir().unwrap();
        let broker = broker(root.path());
        let account = named();
        let Some(Contained {
            guard,
            mut child,
            launch,
            ..
        }) = contained(
            &broker,
            named_launch(&account, 1),
            "exec sleep 60",
            true,
            false,
        )
        else {
            return;
        };
        broker
            .adopt_agent_registration("fixture", "contained", child.id())
            .await
            .unwrap();
        assert!(!settlement_bound(&broker));
        let store = &broker.args.provider_store;
        let launch_id = store
            .begin_contained_account_worker(&launch, Some(guard.identity()))
            .unwrap();
        broker
            .adopt_agent_registration("fixture", "contained", child.id())
            .await
            .unwrap();
        assert!(settlement_bound(&broker));
        let slot = Arc::clone(&broker.direct_eras.settlements.lock()["fixture"].1);
        // A third registration never replaces the filled binding, even when
        // the checks would now refuse it.
        broker
            .sessions
            .lock()
            .insert("fixture".into(), named_launch(&named(), 1));
        broker
            .adopt_agent_registration("fixture", "contained", child.id())
            .await
            .unwrap();
        assert!(Arc::ptr_eq(
            &slot,
            &broker.direct_eras.settlements.lock()["fixture"].1
        ));
        assert!(settlement_bound(&broker));
        child.kill().await.unwrap();
        let key = launch.agent_key();
        wait_until(|| receipt_settled(&broker, &key)).await;
        assert_eq!(
            store.account_worker_exit(&key).unwrap().unwrap().launch,
            launch_id
        );
        drop(guard);
    }
}
