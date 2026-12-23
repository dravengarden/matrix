//! Teardown of a worker whose Provider runs in the account sandbox: the
//! worker counts as stopped only after the daemon confirms that no unit of
//! its session remains. The worker's snapshot names its unit when it is
//! known; the session's durable launch record covers a worker that was lost
//! before (or without) reporting one.

use super::*;

pub(super) struct PendingCoreCommandGuard {
    pub(super) broker: Arc<super::Broker>,
    pub(super) session_id: Option<String>,
    /// Prompt `(session_id, command_id)` counted in `queued_core_prompts`
    /// through routing/discard until this guard drops (R7-M2).
    pub(super) core_prompt: Option<(String, String)>,
    /// Monotonic ingress sequence for `CoreCommand::EnsureSession`, used to
    /// prevent an earlier queued declaration from clearing a later
    /// overflowed adopt-only declaration's fence (R2-H5).
    pub(super) ensure_seq: Option<u64>,
}

impl Drop for PendingCoreCommandGuard {
    fn drop(&mut self) {
        if let Some((sid, cid)) = self.core_prompt.take() {
            self.broker.retire_core_queue_copy(&sid, &cid);
        }
        if let Some(session_id) = self.session_id.take() {
            let mut pending = self.broker.pending_core_commands.lock();
            if let Some(count) = pending.get_mut(&session_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    pending.remove(&session_id);
                }
            }
        }
    }
}

impl Broker {
    pub(super) async fn watch_provider_custody(&self, view: DurableStateView) -> Result<()> {
        self.args
            .provider_store
            .watch_custody(move |provider, account| {
                let view = view.clone();
                async move {
                    let broker = view
                        .0
                        .lock()
                        .as_ref()
                        .and_then(std::sync::Weak::upgrade)
                        .context("custody removal requires a resident broker")?;
                    broker.end_custody_sessions(provider, &account).await
                }
            })
            .await
    }

    async fn end_custody_sessions(
        &self,
        provider: &'static str,
        account: &crate::provider_account::ProviderAccountId,
    ) -> Result<()> {
        let mut affected = HashSet::new();
        for launch in self.sessions.lock().values() {
            if launch.provider == provider && launch.provider_account_id == *account {
                affected.insert(launch.agent_key());
            }
        }
        for peer in self.workers.lock().values() {
            if let Some(launch) = &peer.snapshot.launch
                && launch.provider == provider
                && launch.provider_account_id == *account
            {
                affected.insert(launch.agent_key());
            }
        }
        self.stop_account_sessions(provider, account).await?;
        self.account_workers_quiesced(provider, account).await?;
        let store = Arc::clone(&self.args.provider_store);

        let id = account.clone();
        let affected = tokio::task::spawn_blocking(move || {
            store.retire_custody_sessions(provider, &id, affected)
        })
        .await??;
        for key in affected {
            let sid = key.session_id();
            let gate = self.session_lifecycle_gate(sid);
            let _guard = gate.lock().await;
            if self.args.provider_store.current_agent_key(sid)? != key
                || !self.current_agent_account_matches(sid, provider, account)?
            {
                continue;
            }
            let declaration = self.sessions.lock().get(sid).cloned();
            if declaration.as_ref().is_some_and(|launch| {
                launch.agent_key() != key
                    || launch.provider != provider
                    || launch.provider_account_id != *account
            }) {
                continue;
            }
            self.awaiting_reconnect.lock().remove(sid);
            if declaration.is_none() {
                self.send_controller(Frame::ProviderCustodyRemoved {
                    session_id: sid.into(),
                    agent_no: key.agent_no(),
                    provider: provider.into(),
                    account: account.clone(),
                });
                continue;
            }
            self.terminal_exits.lock().insert(
                sid.to_owned(),
                crate::provider_account::PROVIDER_CUSTODY_REMOVED.into(),
            );
            self.publish_session_state(sid, WorkerState::Exited);
        }
        Ok(())
    }

    pub(super) fn replay_custody_notices(
        &self,
        tx: &mpsc::UnboundedSender<Frame>,
        outer: Option<u16>,
    ) {
        if !Self::supports_custody_notices(outer) {
            return;
        }
        let store = &self.args.provider_store;
        let notices = match store.custody_notices() {
            Ok(notices) => notices,
            Err(error) => {
                tracing::warn!(%error, "reading retired custody notices");
                return;
            }
        };
        for notice in notices {
            if let Frame::ProviderCustodyRemoved {
                session_id,
                agent_no,
                provider,
                account,
            } = &notice
                && !self
                    .permanently_deleted_sessions
                    .lock()
                    .contains(session_id)
                && store
                    .current_agent_key(session_id)
                    .is_ok_and(|key| key.agent_no() == *agent_no)
                && self
                    .current_agent_account_matches(session_id, provider, account)
                    .unwrap_or(false)
                && self.sessions.lock().get(session_id).is_none_or(|s| {
                    s.provider == *provider
                        && s.provider_account_id == *account
                        && s.agent_key().agent_no() == *agent_no
                })
            {
                let _ = tx.send(notice);
            }
        }
    }

    pub(super) fn supports_custody_notices(outer: Option<u16>) -> bool {
        outer.is_some_and(|protocol| {
            protocol >= crate::machine_protocol::PINNED_CUSTODY_PROTOCOL_VERSION
        })
    }

    pub(super) fn send_prompt_refusal(
        &self,
        session_id: &str,
        bound_tx: Option<mpsc::UnboundedSender<Frame>>,
        command_id: String,
        reason: String,
        removed_for_drain: bool,
    ) {
        let frame = Frame::CommandAck {
            busy: None,
            session_id: session_id.to_owned(),
            command_id,
            accepted: false,
            reason: Some(reason),
        };
        if let Some(tx) = bound_tx {
            let _ = tx.send(frame);
        } else {
            self.send_controller(frame);
        }
        self.publish_snapshot_after_prompt_refusal(session_id, removed_for_drain);
    }

    /// Drop queued worker commands for `session_id` and retire any unhanded
    /// prompt ingress records that have no remaining copy in the core queue.
    /// Canonical lock order: `pending_commands -> dispatched_prompts`.
    pub(super) fn clear_pending_commands_and_retire_unhanded(&self, session_id: &str) {
        let mut pending = self.pending_commands.lock();
        let Some(queue) = pending.remove(session_id) else {
            return;
        };
        let mut dispatched = self.dispatched_prompts.lock();
        for cmd in queue {
            if let WorkerCommand::Prompt { command_id, .. } = cmd
                && dispatched.queued_core_prompts_count(session_id, &command_id) == 0
            {
                dispatched.retire_if_unhanded(session_id, &command_id);
            }
        }
    }

    /// A controller lease owns commands that have not reached a worker.
    /// Reconnecting controllers may replay their own outstanding prompts.
    /// Never discard handoff history: only remove the broker's queued copies.
    pub(super) fn retire_controller_pending_prompts(&self) {
        let mut pending = self.pending_commands.lock();
        let mut dispatched = self.dispatched_prompts.lock();
        pending.retain(|session_id, queue| {
            queue.retain(|cmd| {
                if let WorkerCommand::Prompt { command_id, .. } = cmd {
                    if dispatched.queued_core_prompts_count(session_id, command_id) == 0 {
                        dispatched.retire_if_unhanded(session_id, command_id);
                    }
                    false
                } else {
                    true
                }
            });
            !queue.is_empty()
        });
    }

    pub(super) fn retire_core_queue_copy(&self, session_id: &str, command_id: &str) {
        let pending = self.pending_commands.lock();
        let queued_worker = pending.get(session_id).is_some_and(|queue| {
            queue.iter().any(|cmd| {
                matches!(
                    cmd,
                    WorkerCommand::Prompt {
                        command_id: queued_id,
                        ..
                    } if queued_id == command_id
                )
            })
        });
        let mut dispatched = self.dispatched_prompts.lock();
        let remaining_core = dispatched.dec_core_queue(session_id, command_id);
        if remaining_core == 0 && !queued_worker {
            dispatched.retire_if_unhanded(session_id, command_id);
        }
    }

    pub(super) async fn lock_optional_account_fence(
        &self,
        account_id: &crate::provider_account::ProviderAccountId,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        if account_id.is_default() {
            None
        } else {
            Some(
                self.args
                    .provider_store
                    .lock_account_fence_gate(account_id)
                    .await,
            )
        }
    }

    pub(super) fn has_pending_core_command(&self, session_id: &str) -> bool {
        self.pending_core_commands
            .lock()
            .get(session_id)
            .copied()
            .unwrap_or(0)
            > 0
    }

    fn account_session_candidates(
        &self,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
    ) -> (BTreeSet<String>, Vec<String>) {
        let mut candidates = BTreeSet::new();
        let mut errors = Vec::new();
        {
            let sessions = self.sessions.lock();
            for (session_id, launch) in sessions.iter() {
                if launch.provider == provider_id && launch.provider_account_id == *account_id {
                    candidates.insert(session_id.clone());
                }
            }
        }
        {
            let workers = self.workers.lock();
            for (session_id, peer) in workers.iter() {
                if peer.snapshot.launch.as_ref().is_some_and(|launch| {
                    launch.provider == provider_id && launch.provider_account_id == *account_id
                }) {
                    candidates.insert(session_id.clone());
                }
            }
        }
        match self
            .args
            .provider_store
            .account_worker_exits_scan(account_id, provider_id)
        {
            Ok(scan) => {
                for exit in scan.exits {
                    match self.args.provider_store.current_agent_key(&exit.session) {
                        Ok(key) if key == exit.key() => {
                            candidates.insert(exit.session);
                        }
                        Ok(_) if exit.tree_exited => {}
                        Ok(_) => errors.push(format!(
                            "retired agent has an unconfirmed worker: {}",
                            exit.session
                        )),
                        Err(error) => errors.push(format!("agent journal unreadable: {error:#}")),
                    }
                }
                errors.extend(scan.errors);
            }
            Err(error) => {
                errors.push(format!("scanning worker exit receipts: {error:#}"));
            }
        }
        (candidates, errors)
    }

    /// Stop only the incumbent worker for `session_id` under an account fence:
    /// never queues `WorkerCommand::Stop` into `pending_commands` (so a later
    /// `Admit` cannot flush a stale stop onto a replacement worker) and never
    /// installs a session-cancellation marker in `cancelled_sessions`.
    async fn stop_account_worker_incumbent(
        &self,
        session_id: &str,
        provider_id: &str,
    ) -> Result<()> {
        if let Some(worker) = self.workers.lock().get(session_id) {
            let _ = worker.tx.send(Frame::WorkerCommand {
                session_id: session_id.to_owned(),
                command: WorkerCommand::Stop {
                    command_id: format!(
                        "account-fence-stop-{session_id}-{}",
                        uuid::Uuid::new_v4().simple()
                    ),
                },
            });
        }
        if self.args.spawn_mode == SpawnMode::SystemdUser {
            let unit = format!(
                "{}.service",
                worker_unit_name(&self.args.socket, session_id)
            );
            let stop_allowed =
                systemd_exit::stop_allowed(&self.args.provider_store, session_id, &unit)
                    .await
                    .with_context(|| {
                        format!("systemd stop identity unconfirmed for {session_id}")
                    })?;
            let stopped = if stop_allowed {
                let mut command = Command::new("systemctl");
                command.kill_on_drop(true);
                command.args([
                    "--user",
                    "stop",
                    &worker_unit_name(&self.args.socket, session_id),
                ]);
                matches!(
                    tokio::time::timeout(Duration::from_secs(30), command.status()).await,
                    Ok(Ok(status)) if status.success()
                )
            } else {
                true
            };
            let confirmed =
                systemd_exit::confirm_recycled(&self.args.provider_store, session_id, &unit).await;
            if !stopped && let Err(error) = confirmed {
                anyhow::bail!("worker systemd stop for {session_id} was not confirmed: {error}");
            }
        } else {
            let workers = Arc::clone(&self.direct_worker_pids);
            let pid = workers.lock().get(session_id).copied();
            if let Some(pid) = pid
                && !enforce_direct_worker_exit(
                    workers,
                    session_id.to_owned(),
                    pid,
                    DIRECT_WORKER_GRACEFUL_STOP_TIMEOUT,
                    DIRECT_WORKER_TERM_TIMEOUT,
                    DIRECT_WORKER_KILL_TIMEOUT,
                )
                .await
            {
                anyhow::bail!(
                    "direct worker {session_id} (pid {pid}) remained owned after KILL timeout"
                );
            }
        }
        self.args
            .provider_store
            .terminate_account_worker_tree(session_id)
            .await
            .with_context(|| {
                format!("durable worker containment stop unconfirmed for {session_id}")
            })?;
        if crate::provider_account::named_only(provider_id) {
            anyhow::ensure!(
                self.confirm_account_unit_gone(session_id).await,
                "legacy account sandbox unit stop unconfirmed for {session_id}"
            );
        }
        anyhow::ensure!(
            !self.direct_worker_trees.lock().contains(session_id),
            "direct worker subtree exit remains unconfirmed for {session_id}"
        );
        self.args
            .provider_store
            .reconcile_account_worker_boot(session_id)
            .with_context(|| format!("worker boot evidence unconfirmed for {session_id}"))?;
        if let Some(receipt) = self
            .args
            .provider_store
            .account_worker_exit_current(session_id)
            .with_context(|| format!("worker exit journal unconfirmed for {session_id}"))?
        {
            anyhow::ensure!(
                receipt.tree_exited,
                "worker exit journal for {session_id} remains unconfirmed"
            );
        }
        self.workers.lock().remove(session_id);
        // Retire any stale queued `WorkerCommand::Stop` so a future `Admit`
        // cannot deliver a leftover stop to a fresh replacement worker.
        if let Some(queue) = self.pending_commands.lock().get_mut(session_id) {
            queue.retain(|cmd| !matches!(cmd, WorkerCommand::Stop { .. }));
        }
        Ok(())
    }

    /// Stop and confirm exit of every live or durably unconfirmed worker
    /// session belonging to `(provider_id, account_id)` after the account's
    /// durable fence is set. Attempts every candidate before reporting any
    /// unconfirmed exits.
    pub(super) async fn stop_account_sessions(
        &self,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
    ) -> Result<Vec<String>> {
        let (candidates, mut failures) = self.account_session_candidates(provider_id, account_id);
        let mut stopped = Vec::new();
        for session_id in candidates {
            if !self.current_agent_account_matches(&session_id, provider_id, account_id)? {
                continue;
            }
            let gate = self.session_lifecycle_gate(&session_id);
            let key = self.args.provider_store.current_agent_key(&session_id)?;
            let (ticket, _guard) = match self.lock_worker_stop(&key, Some(account_id), &gate).await
            {
                Ok(locked) => locked,
                Err(error) => {
                    failures.push(format!("{session_id}: {error:#}"));
                    continue;
                }
            };
            if !self.current_agent_account_matches(&session_id, provider_id, account_id)? {
                continue;
            }
            if let Some(ticket) = ticket {
                match self.stop_admission_worker_locked(&session_id, ticket).await {
                    Ok(()) => stopped.push(session_id),
                    Err(error) => failures.push(format!("{session_id}: {error:#}")),
                }
                continue;
            }
            let launch_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            let mut still_launching = false;
            while self.launching.lock().contains(&session_id) {
                if tokio::time::Instant::now() >= launch_deadline {
                    still_launching = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            if still_launching {
                failures.push(format!(
                    "account session {session_id} is still mid-launch; retry stop fence"
                ));
                continue;
            }
            let mut journal_error = false;
            if let Err(error) = self
                .args
                .provider_store
                .reconcile_account_worker_boot(&session_id)
            {
                failures.push(format!(
                    "worker boot evidence unconfirmed for {session_id}: {error:#}"
                ));
                journal_error = true;
            }
            let durable_unconfirmed = match self
                .args
                .provider_store
                .account_worker_exit_current(&session_id)
            {
                Ok(Some(receipt)) => !receipt.tree_exited,
                Ok(None) => false,
                Err(error) => {
                    failures.push(format!(
                        "worker exit journal unreadable for {session_id}: {error:#}"
                    ));
                    journal_error = true;
                    false
                }
            };
            let has_local = self.workers.lock().contains_key(&session_id)
                || self.direct_worker_pids.lock().contains_key(&session_id)
                || self.direct_worker_trees.lock().contains(&session_id);
            let has_unit = if self.args.spawn_mode == SpawnMode::SystemdUser {
                let unit = format!(
                    "{}.service",
                    worker_unit_name(&self.args.socket, &session_id)
                );
                match systemd_exit::unit_inactive(&unit).await {
                    Ok(inactive) => !inactive,
                    Err(error) => {
                        failures.push(format!(
                            "checking worker unit state for {session_id}: {error:#}"
                        ));
                        journal_error = true;
                        false
                    }
                }
            } else {
                false
            };
            // Always attempt to stop a verified live peer/PID/unit even when
            // its durable receipt or boot journal is corrupt (R3-M4), while
            // withholding confirmation via `failures`.
            if !has_local && !has_unit && !durable_unconfirmed {
                if !journal_error
                    && crate::provider_account::named_only(provider_id)
                    && !self.confirm_account_unit_gone(&session_id).await
                {
                    failures.push(format!(
                        "legacy account sandbox unit stop unconfirmed for {session_id}"
                    ));
                }
                continue;
            }
            self.awaiting_reconnect.lock().remove(&session_id);
            match self
                .stop_account_worker_incumbent(&session_id, provider_id)
                .await
            {
                Ok(()) if !journal_error => stopped.push(session_id),
                Ok(()) => {}
                Err(error) => failures.push(format!("{session_id}: {error:#}")),
            }
        }
        if crate::provider_account::named_only(provider_id) {
            let store = Arc::clone(&self.args.provider_store);
            let acct = account_id.clone();
            match tokio::task::spawn_blocking(move || store.confirm_account_cga_units_gone(&acct))
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => failures.push(format!("legacy account units: {error:#}")),
                Err(error) => failures.push(format!("legacy account unit check failed: {error}")),
            }
        }
        anyhow::ensure!(
            failures.is_empty(),
            "account worker stop unconfirmed: {}",
            failures.join("; ")
        );
        Ok(stopped)
    }

    fn has_account_worker_owner(&self, sid: &str) -> bool {
        // Match claim_ensure_slot's workers -> launching lock order.
        if self.workers.lock().contains_key(sid) || self.launching.lock().contains(sid) {
            return true;
        }
        if self.awaiting_reconnect.lock().contains(sid) {
            return true;
        }
        self.direct_worker_pids.lock().contains_key(sid)
            || self.direct_worker_trees.lock().contains(sid)
    }

    /// Called under the session lifecycle gate. A lost reaper may leave a
    /// same-boot launch marked live after its tree exits. Reuse the exact
    /// incarnation proof (not just stable unit inactivity) before settling
    /// the journal. Neither proof may stop a live worker.
    async fn account_worker_exit_quiesced(
        &self,
        sid: &str,
        retained_launch: Option<&StartSession>,
    ) -> Result<bool> {
        if self.has_account_worker_owner(sid) {
            return Ok(false);
        }
        if self.args.spawn_mode == SpawnMode::SystemdUser {
            let unit = self.worker_service(sid);
            if !systemd_exit::unit_inactive(&unit)
                .await
                .with_context(|| format!("checking worker unit state for {sid}"))?
            {
                return Ok(false);
            }
        }
        self.account_worker_receipt_quiesced(sid, retained_launch)
            .await
    }

    fn worker_service(&self, sid: &str) -> String {
        format!("{}.service", worker_unit_name(&self.args.socket, sid))
    }

    /// The journal half of [`Self::account_worker_exit_quiesced`], for a caller
    /// that has just observed the worker unit inactive. A launch after that
    /// observation journals an unexited receipt before it starts the unit.
    async fn account_worker_receipt_quiesced(
        &self,
        sid: &str,
        retained_launch: Option<&StartSession>,
    ) -> Result<bool> {
        let store = &self.args.provider_store;
        store.reconcile_account_worker_boot(sid)?;
        let Some(mut receipt) = store.account_worker_exit_current(sid)? else {
            return Ok(retained_launch.is_none() && !self.has_account_worker_owner(sid));
        };
        if !receipt.tree_exited {
            let Some(boot) = crate::boot_identity::current()? else {
                return Ok(false);
            };
            if receipt.boot != Some(boot) || self.has_account_worker_owner(sid) {
                return Ok(false);
            }
            let confirmed = match (self.args.spawn_mode, &receipt.systemd) {
                (SpawnMode::SystemdUser, Some(binding))
                    if binding.boot == boot && !binding.invocation.is_nil() =>
                {
                    // Checks the recorded unit's incarnation and job state
                    // on both sides of the cgroup-empty observation, then
                    // records exit using the observed launch ID.
                    systemd_exit::confirm(store, sid).await
                }
                (SpawnMode::Direct, None) => (|| {
                    let launcher = receipt
                        .launcher
                        .as_ref()
                        .context("worker launcher missing")?;
                    // The launcher is the original broker, not the worker
                    // child. Its exit alone cannot prove a legacy uncontained
                    // Direct worker's tree gone after a broker restart.
                    let tree = receipt
                        .containment
                        .as_ref()
                        .context("Direct containment missing")?;
                    anyhow::ensure!(
                        launcher.boot == boot && tree.owner() == launcher,
                        "Direct worker ownership mismatch"
                    );
                    anyhow::ensure!(launcher.exited()?, "worker launcher still alive");
                    tree.confirm_empty()?;
                    anyhow::ensure!(
                        !self.has_account_worker_owner(sid),
                        "worker owner appeared during exit observation"
                    );
                    store.record_account_worker_exit_current(sid, &receipt.account, receipt.launch)
                })(),
                _ => return Ok(false),
            };
            if let Err(error) = confirmed {
                tracing::debug!(session = sid, %error, "same-boot worker exit unconfirmed");
                return Ok(false);
            }
            // The store's exit writer CASes the launch ID under its journal
            // lock. Also reject a replacement observed after the proof.
            let Some(current) = store.account_worker_exit_current(sid)? else {
                return Ok(false);
            };
            if current.launch != receipt.launch
                || current.account != receipt.account
                || !current.tree_exited
            {
                return Ok(false);
            }
            receipt = current;
        }
        Ok(!self.has_account_worker_owner(sid)
            && retained_launch.is_none_or(|launch| {
                store
                    .account_worker_exit_matches_retained(launch, &receipt)
                    .unwrap_or(false)
            }))
    }

    /// Verify every worker belonging to `(provider_id, account_id)` is fully
    /// quiescent (not launching, no connected peer/PID/active unit, durable
    /// exit confirmed, and no legacy `cga-*` units). Used before home removal.
    pub(super) async fn account_workers_quiesced(
        &self,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
    ) -> Result<()> {
        let (candidates, scan_errors) = self.account_session_candidates(provider_id, account_id);
        anyhow::ensure!(
            scan_errors.is_empty(),
            "worker exit journal scan unconfirmed: {}",
            scan_errors.join("; ")
        );
        for session_id in candidates {
            let gate = self.session_lifecycle_gate(&session_id);
            let _guard = gate.lock().await;
            if !self.current_agent_account_matches(&session_id, provider_id, account_id)? {
                continue;
            }
            anyhow::ensure!(
                self.account_worker_exit_quiesced(&session_id, None).await?,
                "account session {session_id} worker exit is unconfirmed"
            );
            if crate::provider_account::named_only(provider_id) {
                anyhow::ensure!(
                    self.confirm_account_unit_gone(&session_id).await,
                    "legacy account sandbox unit remains for {session_id}"
                );
            }
        }
        if crate::provider_account::named_only(provider_id) {
            let store = Arc::clone(&self.args.provider_store);
            let acct = account_id.clone();
            tokio::task::spawn_blocking(move || store.confirm_account_cga_units_gone(&acct))
                .await
                .map_err(anyhow::Error::from)??;
        }
        Ok(())
    }

    async fn native_conversation_candidate_quiesced(
        &self,
        sid: &str,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
        native_conversation_id: &str,
    ) -> Result<bool> {
        let gate = self.session_lifecycle_gate(sid);
        // GC is best-effort: never queue behind a session lifecycle operation
        // while holding the account fence (or the active purge guard).
        let Ok(_guard) = gate.try_lock() else {
            return Ok(false);
        };
        if !self.current_agent_account_matches(sid, provider_id, account_id)? {
            // Retired-agent tree exit was established by the advance.
            return Ok(true);
        }
        let declaration_pins_target = |launch: &StartSession| {
            launch.provider == provider_id
                && &launch.provider_account_id == account_id
                && (launch.agent_session_id.as_deref() == Some(native_conversation_id)
                    || launch
                        .native_fork
                        .as_ref()
                        .is_some_and(|fork| fork.agent_session_id == native_conversation_id))
        };
        let retained_launch = self
            .sessions
            .lock()
            .get(sid)
            .filter(|launch| {
                launch.provider == provider_id && &launch.provider_account_id == account_id
            })
            .cloned();
        if retained_launch
            .as_ref()
            .is_some_and(declaration_pins_target)
            || self
                .sessions
                .lock()
                .get(sid)
                .is_some_and(declaration_pins_target)
        {
            return Ok(false);
        }
        if self.has_account_worker_owner(sid) {
            return Ok(false);
        }
        // The caller confirms the account's legacy `cga-*` units once. It holds
        // for every session, so this must not repeat it for each of them.
        self.account_worker_receipt_quiesced(sid, retained_launch.as_ref())
            .await
    }

    /// Cheap answers first: a worker this broker owns needs no process, and
    /// one bounded query covers the units of every other candidate.
    async fn native_conversation_units_quiesced(
        &self,
        candidates: &BTreeSet<String>,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
    ) -> Result<bool> {
        for sid in candidates {
            if self.has_account_worker_owner(sid)
                && self.current_agent_account_matches(sid, provider_id, account_id)?
            {
                return Ok(false);
            }
        }
        if self.args.spawn_mode != SpawnMode::SystemdUser {
            return Ok(true);
        }
        let mut units = Vec::with_capacity(candidates.len());
        for sid in candidates {
            if self.current_agent_account_matches(sid, provider_id, account_id)? {
                units.push(self.worker_service(sid));
            }
        }
        let inactive = systemd_exit::inactive_units(&units)
            .await
            .context("checking the worker units of the account")?;
        Ok(units.iter().all(|unit| inactive.contains(unit)))
    }

    /// Verify that EVERY potentially relevant writer for `(provider_id, account_id)`
    /// — including `source_session_id`, live/launching/reconnecting broker
    /// sessions, and every durable `account_worker_exit` journal entry surviving
    /// a broker restart — has confirmed tree exit before purging a conversation
    /// in the account's shared `native/home`.
    pub(super) async fn native_conversation_writer_quiesced(
        &self,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
        source_session_id: &str,
        native_conversation_id: &str,
    ) -> Result<bool> {
        let (mut candidates, scan_errors) =
            self.account_session_candidates(provider_id, account_id);
        if !scan_errors.is_empty() {
            anyhow::bail!(
                "account worker exit journals unreadable: {}",
                scan_errors.join("; ")
            );
        }
        candidates.insert(source_session_id.to_owned());
        if !self
            .native_conversation_units_quiesced(&candidates, provider_id, account_id)
            .await?
        {
            return Ok(false);
        }
        let declaration_pins_target = |launch: &StartSession| {
            launch.provider == provider_id
                && &launch.provider_account_id == account_id
                && (launch.agent_session_id.as_deref() == Some(native_conversation_id)
                    || launch
                        .native_fork
                        .as_ref()
                        .is_some_and(|fork| fork.agent_session_id == native_conversation_id))
        };
        for sid in &candidates {
            if !self
                .native_conversation_candidate_quiesced(
                    sid,
                    provider_id,
                    account_id,
                    native_conversation_id,
                )
                .await?
            {
                return Ok(false);
            }
        }
        // Final check across broker maps for any un-scoped worker holding the UUID
        // or newly declared session/launch referencing the target account.
        let account_sids: Vec<String> = {
            let sessions = self.sessions.lock();
            if sessions.values().any(declaration_pins_target) {
                return Ok(false);
            }
            sessions
                .iter()
                .filter(|(_, launch)| {
                    launch.provider == provider_id && &launch.provider_account_id == account_id
                })
                .map(|(sid, _)| sid.clone())
                .collect()
        };
        if account_sids.iter().any(|sid| !candidates.contains(sid)) {
            return Ok(false);
        }
        if !account_sids.is_empty() {
            let launching = self.launching.lock();
            if account_sids.iter().any(|sid| launching.contains(sid)) {
                return Ok(false);
            }
            drop(launching);
            let reconnect = self.awaiting_reconnect.lock();
            if account_sids.iter().any(|sid| reconnect.contains(sid)) {
                return Ok(false);
            }
            drop(reconnect);
            let pids = self.direct_worker_pids.lock();
            if account_sids.iter().any(|sid| pids.contains_key(sid)) {
                return Ok(false);
            }
            drop(pids);
            let trees = self.direct_worker_trees.lock();
            if account_sids.iter().any(|sid| trees.contains(sid)) {
                return Ok(false);
            }
        }
        {
            let workers = self.workers.lock();
            for peer in workers.values() {
                if peer.snapshot.agent_session_id.as_deref() == Some(native_conversation_id)
                    || peer.snapshot.launch.as_ref().is_some_and(|launch| {
                        launch.provider == provider_id && &launch.provider_account_id == account_id
                    })
                {
                    return Ok(false);
                }
            }
        }
        if crate::provider_account::named_only(provider_id) {
            let store = Arc::clone(&self.args.provider_store);
            let acct = account_id.clone();
            tokio::task::spawn_blocking(move || store.confirm_account_cga_units_gone(&acct))
                .await
                .map_err(anyhow::Error::from)??;
        }
        Ok(true)
    }

    /// `true` when the daemon confirmed every account unit of the session
    /// gone (stopping any a lost worker left behind), or it has none.
    pub(super) async fn confirm_account_unit_gone(&self, session_id: &str) -> bool {
        let unit = self
            .workers
            .lock()
            .get(session_id)
            .and_then(|worker| worker.snapshot.account_unit.clone())
            .map(|unit| unit.unit);
        let store = Arc::clone(&self.args.provider_store);
        let session = session_id.to_owned();
        let confirmed = tokio::task::spawn_blocking(move || {
            if let Some(unit) = &unit {
                store.confirm_account_unit_gone(unit)?;
            }
            store.confirm_session_account_units_gone(&store.current_agent_key(&session)?)
        })
        .await;
        match confirmed {
            Ok(Ok(())) => true,
            outcome => {
                tracing::error!(
                    session = session_id,
                    ?outcome,
                    "account sandbox unit stop unconfirmed"
                );
                false
            }
        }
    }

    pub(super) async fn handle_readmit_account_session(
        self: &Arc<Self>,
        session: StartSession,
        binding: crate::provider_account::PreparedBinding,
        command_id: String,
    ) {
        let session_id = session.session_id.clone();
        let result = match self.claim_worker_spawn(&session) {
            Ok(lease) => {
                crate::account_admission::finite(
                    lease,
                    &self.args.provider_store,
                    self.readmit_account_session(session, &binding),
                )
                .await
            }
            Err(error) => Err(error),
        };
        let busy = result
            .as_ref()
            .err()
            .and_then(crate::account_admission::busy);
        self.send_controller(Frame::CommandAck {
            busy,
            session_id,
            command_id,
            accepted: result.is_ok(),
            reason: result.err().map(|error| error.to_string()),
        });
    }
    pub(super) fn revoke_cache_protection(
        &self,
        session: &StartSession,
        session_id: &str,
        reason: &'static str,
    ) {
        let configuration = session.provider_behavior.as_ref().map_or_else(
            || crate::provider_behavior::legacy_behavior(&session.provider).configuration,
            |behavior| behavior.configuration.clone(),
        );
        if !crate::deepseek_cache::supported_behavior(&configuration) {
            return;
        }
        #[cfg(test)]
        self.revoked_cache_protection
            .lock()
            .push((session_id.to_owned(), reason));
        let provider = session.provider.clone();
        let session_id = session_id.to_owned();
        tokio::spawn(async move {
            if let Err(error) =
                crate::deepseek_cache::revoke_local_snapshot(&configuration, &session_id).await
            {
                tracing::warn!(
                    provider,
                    session = %session_id,
                    reason,
                    %error,
                    "failed to revoke DeepSeek cache-protection snapshot"
                );
            } else {
                tracing::debug!(
                    provider,
                    session = %session_id,
                    reason,
                    "revoked DeepSeek cache-protection snapshot"
                );
            }
        });
    }
}

pub(super) fn cutover_concurrency() -> usize {
    std::thread::available_parallelism()
        .map_or(4, std::num::NonZeroUsize::get)
        .div_ceil(2)
        .clamp(2, 8)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn new_registered_peer(
    session_id: &str,
    epoch: &str,
    generation: &str,
    executable: Option<String>,
    connection_id: u64,
    tx: mpsc::UnboundedSender<Frame>,
    welcomed: bool,
    drain_requested: bool,
) -> WorkerPeer {
    WorkerPeer {
        agent_no: None,
        connection_id,
        epoch: epoch.to_owned(),
        tx,
        snapshot: WorkerSnapshot {
            agent_no: None,
            session_id: session_id.to_owned(),
            worker_epoch: epoch.to_owned(),
            generation: generation.to_owned(),
            executable,
            launch: None,
            state: crate::runtime_wire::WorkerState::Starting,
            agent_session_id: None,
            native_thread_materialized: None,
            current_turn_id: None,
            supports_current_turn: false,
            delivery_controls: crate::runtime_wire::DeliveryControls::default(),
            btw: None,
            wrap_up_steering: false,
            supports_subagent_cancel: false,
            last_runtime_seq: 0,
            pending_permissions: Vec::new(),
            config_options: None,
            context_used: None,
            context_size: None,
            pending_prompt_count: 0,
            drain_requested,
            exit_detail: None,
            background_tasks: None,
            reports_worker_pins: false,
            worker_pinned_background_tasks: None,
            native_cycle_id: None,
            native_cycle_active: false,
            incarnation: None,
            account_unit: None,
            uncertain_effect: None,
            crashed_drain_active: false,
        },
        acked_runtime_seq: 0,
        earliest_unacked_seq: None,
        highest_runtime_seq: 0,
        hibernating: Default::default(),
        replay_gate: None,
        welcomed,
        replay_deferred: false,
        last_seen: Instant::now(),
        receive_probe: None,
        liveness: None,
        negotiated_protocol: 0,
        raw_wrap_up_steering: false,
        hint_tx: None,
        diag_reply_tx: None,
        last_hinted_target: None,
        crashed_drain_fenced: false,
        floor_confined: false,
        host_cgroup_confined: false,
        floor_binding: None,
        peer_pid: None,
        pending_prompt_watermark_seq: 0,
        validated_terminal_detail: None,
    }
}

pub(super) fn enqueue_pending_prompt(
    pending: &mut HashMap<String, VecDeque<WorkerCommand>>,
    session_id: &str,
    command_id: &str,
    command: WorkerCommand,
) -> Option<(String, String)> {
    let queue = pending.entry(session_id.to_owned()).or_default();
    if !queue
        .iter()
        .any(|queued| super::worker_command_id(queued) == Some(command_id))
    {
        queue.push_back(command);
    }
    None
}

pub(super) fn evicted_command_digest(command_id: &str) -> [u8; 16] {
    use sha2::Digest as _;
    let hash = sha2::Sha256::digest(command_id.as_bytes());
    let mut out = [0_u8; 16];
    out.copy_from_slice(&hash[..16]);
    out
}

/// Sanitize a worker snapshot for the currently attached Controller using exact
/// `(controller_outer_protocol, controller_runtime_protocol, worker_protocol)`
/// and broker-verified provider identity (fails closed if provider is missing).
pub(super) fn sanitize_snapshot_for_controller(
    snapshot: &mut WorkerSnapshot,
    raw_wrap_up: bool,
    worker_protocol: u16,
    controller_outer_protocol: Option<u16>,
    controller_runtime_protocol: u16,
    declared_provider: Option<&str>,
) {
    let provider = snapshot
        .launch
        .as_ref()
        .map(|launch| launch.provider.as_str())
        .or(declared_provider);
    let provider_version = snapshot
        .launch
        .as_ref()
        .filter(|launch| !launch.provider_generation_digest.trim().is_empty())
        .map(|launch| launch.provider_version.as_str());
    crate::wrap_up::clamp_delivery_capabilities_for_provider_version(
        provider,
        provider_version,
        &mut snapshot.supports_current_turn,
        &mut snapshot.delivery_controls.next_checkpoint,
    );
    let min_runtime_protocol = worker_protocol.min(controller_runtime_protocol);
    snapshot.wrap_up_steering = crate::wrap_up::effective_wrap_up_steering(
        provider,
        raw_wrap_up,
        controller_outer_protocol,
        min_runtime_protocol,
        true,
    );
    strip_experiment_for_controller_protocol(snapshot, controller_outer_protocol);
}

/// Strip `SessionExtensions.experiment` from an outbound `WorkerSnapshot` copy
/// whenever the target Controller's outer Machine protocol is below 62 (or
/// unannounced), without mutating the broker's stored declaration.
pub(super) fn strip_experiment_for_controller_protocol(
    snapshot: &mut WorkerSnapshot,
    controller_outer_protocol: Option<u16>,
) {
    if controller_outer_protocol
        .is_none_or(|proto| proto < crate::machine_protocol::EXPERIMENT_EXTENSIONS_PROTOCOL_VERSION)
        && let Some(launch) = snapshot.launch.as_mut()
        && let Some(extensions) = launch.extensions.as_mut()
    {
        extensions.experiment = None;
    }
}

// An idle draining worker is a candidate for rollout, not necessarily ready.
pub(super) fn idle_draining(worker: &WorkerPeer) -> bool {
    worker.snapshot.drain_requested
        && worker.snapshot.current_turn_id.is_none()
        && matches!(
            worker.snapshot.state,
            WorkerState::Running | WorkerState::Draining
        )
}

pub(super) fn crashed_or_draining_prompt_refusal(
    worker: &WorkerPeer,
    expected_epoch: Option<&str>,
) -> Option<&'static str> {
    if worker.crashed_drain_fenced {
        return Some("unhanded: crashed worker is draining; retry on replacement");
    }
    if worker.snapshot.state == crate::runtime_wire::WorkerState::Crashed {
        return Some("unhanded: crashed worker is draining for rollout; retry on replacement");
    }
    if expected_epoch.is_some_and(|exp| exp != worker.epoch) {
        return Some("unhanded: worker epoch changed before prompt admission");
    }
    None
}

pub(super) fn is_departing_cleanup_command(command: &crate::execution_protocol::Command) -> bool {
    match command {
        crate::execution_protocol::Command::Invoke { invocation, .. } => {
            matches!(
                invocation.method.as_str(),
                "process/terminate"
                    | "process/read"
                    | crate::execution_host::user_mcp::USER_MCP_STOP_METHOD
            )
        }
        crate::execution_protocol::Command::Observe { .. }
        | crate::execution_protocol::Command::Events { .. } => true,
        crate::execution_protocol::Command::Describe
        | crate::execution_protocol::Command::Shutdown => false,
    }
}

pub(super) fn departing_cleanup_allows(
    broker: &super::Broker,
    session_id: &str,
    epoch: &str,
    request: &crate::execution_protocol::RuntimeRequest,
) -> bool {
    is_departing_cleanup_command(&request.command)
        && broker
            .departing_cleanup
            .lock()
            .get(session_id)
            .is_some_and(|entry| entry.epoch == epoch && entry.binding == request.binding)
}

pub(super) fn backfill_departing_launch(broker: &super::Broker, snapshot: &mut WorkerSnapshot) {
    if snapshot.launch.is_some()
        || !snapshot.has_connected_owner()
        || snapshot.state == crate::runtime_wire::WorkerState::Crashed
        || snapshot.exit_detail.is_some()
    {
        return;
    }
    let departing = broker.departing_cleanup.lock();
    if let Some(launch) = departing
        .get(&snapshot.session_id)
        .filter(|entry| entry.epoch == snapshot.worker_epoch)
        .and_then(|entry| entry.launch.clone())
    {
        snapshot.launch = Some(launch);
    }
}

pub(super) fn annotate_departing_snapshot_locked(
    departing: &std::collections::HashMap<String, super::wrap_up::DepartingCleanup>,
    snapshot: &mut WorkerSnapshot,
) {
    if !snapshot.has_connected_owner()
        || snapshot.state == crate::runtime_wire::WorkerState::Crashed
        || snapshot.exit_detail.is_some()
    {
        return;
    }
    let Some(entry) = departing
        .get(&snapshot.session_id)
        .filter(|entry| entry.epoch == snapshot.worker_epoch)
    else {
        return;
    };
    if snapshot.launch.is_none()
        && let Some(launch) = entry.launch.clone()
    {
        snapshot.launch = Some(launch);
    }
    snapshot.state = crate::runtime_wire::WorkerState::Exited;
    snapshot.exit_detail = None;
}

pub(super) fn annotate_departing_snapshot(broker: &super::Broker, snapshot: &mut WorkerSnapshot) {
    let departing = broker.departing_cleanup.lock();
    annotate_departing_snapshot_locked(&departing, snapshot);
}

impl Broker {
    /// Release a departing-cleanup guard after an unconfirmed stop and
    /// republish the still-live worker's un-annotated snapshot so Controller
    /// restores `Running` (and clears broker-observed departing authority)
    /// strictly before receiving the rejection `CommandAck`.
    pub(super) fn release_departing_cleanup_and_republish(
        &self,
        guard: &mut Option<super::wrap_up::DepartingCleanupGuard>,
    ) {
        let Some(guard) = guard.take() else {
            return;
        };
        let session_id = guard.session_id.clone();
        let epoch = guard.epoch.clone();
        drop(guard);
        let mut snapshot = self
            .workers
            .lock()
            .get(&session_id)
            .filter(|worker| worker.epoch == epoch)
            .map(|worker| worker.snapshot.clone());
        if let Some(snapshot) = snapshot.as_mut()
            && snapshot.launch.is_none()
        {
            snapshot.launch = self.sessions.lock().get(&session_id).cloned();
        }
        if let Some(snapshot) = snapshot {
            self.send_controller(Frame::Snapshot {
                worker: Box::new(snapshot),
            });
        }
    }
}

/// Remove any queued copy matching `command_id` after handoff or definitive refusal;
/// returns `true` when at least one entry was removed while the session has a
/// connected `Crashed` worker so the caller refreshes Controller's queue count (R11-H6, R12-M5).
pub(super) fn purge_queued_prompt_copy(
    pending: &mut std::collections::HashMap<String, std::collections::VecDeque<WorkerCommand>>,
    workers: &std::collections::HashMap<String, WorkerPeer>,
    session_id: &str,
    command_id: &str,
) -> bool {
    let Some(queue) = pending.get_mut(session_id) else {
        return false;
    };
    let before = queue.len();
    queue.retain(
        |cmd| !matches!(cmd, WorkerCommand::Prompt { command_id: qid, .. } if qid == command_id),
    );
    let removed = queue.len() < before;
    if queue.is_empty() {
        pending.remove(session_id);
    }
    removed
        && workers.get(session_id).is_some_and(|w| {
            w.snapshot.drain_requested
                || w.snapshot.state == crate::runtime_wire::WorkerState::Crashed
        })
}

pub(super) fn sanitize_capability_event(
    update: &mut serde_json::Value,
    raw_wrap_up: bool,
    worker_protocol: u16,
    controller_outer_protocol: Option<u16>,
    controller_runtime_protocol: u16,
    declared_provider: Option<&str>,
) {
    let eff = crate::wrap_up::effective_wrap_up_steering(
        declared_provider,
        raw_wrap_up,
        controller_outer_protocol,
        worker_protocol.min(controller_runtime_protocol),
        true,
    );
    if let Some(obj) = update.as_object_mut() {
        if declared_provider.is_none_or(crate::wrap_up::is_antigravity_provider) {
            obj.insert("currentTurn".into(), serde_json::Value::Bool(false));
            obj.insert("nextCheckpoint".into(), serde_json::Value::Bool(false));
        }
        obj.insert("wrapUpSteering".into(), serde_json::Value::Bool(eff));
    }
}

impl DurableStateView {
    /// Stop and confirm exit of every live or unconfirmed worker session bound
    /// to `(provider_id, account_id)`. Fails closed if the broker is not
    /// attached or any matching worker cannot be confirmed stopped.
    pub async fn stop_account_sessions(
        &self,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
    ) -> Result<Vec<String>> {
        let broker = self
            .0
            .lock()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .context("machine broker is unavailable to stop account sessions")?;
        broker.stop_account_sessions(provider_id, account_id).await
    }

    /// Verify every worker bound to `(provider_id, account_id)` has exited
    /// before removing the account's home.
    pub async fn account_workers_quiesced(
        &self,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
    ) -> Result<()> {
        let broker = self
            .0
            .lock()
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .context("machine broker is unavailable to verify account quiescence")?;
        broker
            .account_workers_quiesced(provider_id, account_id)
            .await
    }

    /// Verify that `source_session_id` has confirmed writer exit and no live
    /// or launching worker of `(provider_id, account_id)` references
    /// `native_conversation_id`. Returns `Ok(false)` when busy / unconfirmed.
    pub async fn native_conversation_writer_quiesced(
        &self,
        provider_id: &str,
        account_id: &crate::provider_account::ProviderAccountId,
        source_session_id: &str,
        native_conversation_id: &str,
    ) -> Result<bool> {
        let Some(broker) = self.0.lock().as_ref().and_then(std::sync::Weak::upgrade) else {
            return Ok(false);
        };
        broker
            .native_conversation_writer_quiesced(
                provider_id,
                account_id,
                source_session_id,
                native_conversation_id,
            )
            .await
    }
}

#[cfg(test)]
mod account_fence_tests {
    use super::*;
    use crate::machine_plugins::MachinePluginStore;

    #[cfg(target_os = "linux")]
    mod same_boot {
        use super::*;
        use crate::machine_plugins::SystemdWorker;
        use crate::provider_account::ProviderAccountId;
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

        fn broker_fixture(root: &Path, spawn_mode: SpawnMode) -> (Arc<Broker>, ProviderAccountId) {
            let store = MachinePluginStore::new_for_account_fence_test(root);
            let broker = Arc::new(Broker::new(MachineBrokerArgs {
                socket: root.join("broker.sock"),
                worker_command: PathBuf::from("false"),
                desired_generation: String::new(),
                spawn_mode,
                worker_environment: BTreeMap::new(),
                provider_store: Arc::new(store),
                worktree_root: root.join("worktrees").into(),
                configured_workspaces: None,
                worker_ready_timeout: Duration::from_secs(1),
                call_context_root: None,
                memory_relay: None,
                host_ipv4_only_egress: None,
            }));
            let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
            (broker, account)
        }

        fn hibernated_custody_worker(root: &Path) -> (Arc<Broker>, ProviderAccountId) {
            let (broker, account) = broker_fixture(root, SpawnMode::Direct);
            let store = &broker.args.provider_store;
            store
                .use_device_config(crate::config::Handle::new(
                    crate::config::check_text(
                        crate::config::Scope::Device,
                        r#"schema = 1
[auth]
pinned_custody_allowed = ["matrix-pi-anthropic"]"#,
                        None,
                    )
                    .config
                    .unwrap(),
                ))
                .unwrap();
            let launch: StartSession = serde_json::from_value(serde_json::json!({
                "session_id":"sess-hibernated", "provider":"matrix-pi-anthropic", "provider_account_id":account,
                "provider_version":"fixture","provider_generation_digest":format!("sha256:{}", "1".repeat(64)),
                "provider_auth_generation":1, "cwd":"/tmp","generation":"gen-1"
            })).unwrap();
            let id = store.begin_bound_account_worker(&launch).unwrap();
            store
                .record_account_worker_exit(&launch.agent_key(), &account, id)
                .unwrap();
            assert!(broker.sessions.lock().is_empty());
            (broker, account)
        }

        fn assert_custody_notice(frame: Frame, expected: &ProviderAccountId) {
            assert!(
                matches!(frame, Frame::ProviderCustodyRemoved { session_id, agent_no:1, provider, account }
                if session_id == "sess-hibernated" && provider == "matrix-pi-anthropic" && account == *expected)
            );
        }

        #[tokio::test]
        async fn custody_removal_notifies_hibernated_journal_only_session() {
            let tmp = tempfile::tempdir().unwrap();
            let (broker, account) = hibernated_custody_worker(tmp.path());
            let (tx, mut rx) = mpsc::unbounded_channel();
            broker.install_controller(tx);
            broker
                .end_custody_sessions("matrix-pi-anthropic", &account)
                .await
                .unwrap();
            assert_custody_notice(rx.try_recv().unwrap(), &account);
            assert!(broker.sessions.lock().is_empty());
        }

        #[tokio::test]
        async fn custody_removal_replays_after_broker_restart_and_reconnect() {
            let tmp = tempfile::tempdir().unwrap();
            let (broker, account) = hibernated_custody_worker(tmp.path());
            drop(broker);
            let (broker, _) = broker_fixture(tmp.path(), SpawnMode::Direct);
            broker
                .end_custody_sessions("matrix-pi-anthropic", &account)
                .await
                .unwrap();
            drop(broker);
            let (broker, other) = broker_fixture(tmp.path(), SpawnMode::Direct);
            let root = |id| {
                broker
                    .args
                    .provider_store
                    .for_account(id)
                    .unwrap()
                    .auth_watch_root()
                    .parent()
                    .unwrap()
                    .to_owned()
            };
            let file = std::fs::read_dir(root(&account))
                .unwrap()
                .flatten()
                .find(|e| e.file_name().to_string_lossy().starts_with("ended-"))
                .unwrap();
            std::fs::copy(file.path(), root(&other).join(file.file_name())).unwrap();
            let floor = crate::machine_protocol::PINNED_CUSTODY_PROTOCOL_VERSION;
            for protocol in [floor - 1, floor, floor] {
                let (tx, mut rx) = mpsc::unbounded_channel();
                broker.attach_controller_with_outer(PROTOCOL_VERSION, Some(protocol), &tx, None);
                assert!(matches!(rx.try_recv(), Ok(Frame::Welcome { .. })));
                if protocol >= floor {
                    assert_custody_notice(rx.try_recv().unwrap(), &account);
                }
                assert!(rx.try_recv().is_err());
            }
        }

        #[tokio::test]
        async fn custody_removal_fences_launch_and_waits_for_worker_exit() {
            use crate::config::{Handle, Scope, check_text};
            let tmp = tempfile::tempdir().unwrap();
            let (broker, account) = broker_fixture(tmp.path(), SpawnMode::Direct);
            let store = &broker.args.provider_store;
            let view = DurableStateView::default();
            view.attach(&broker);
            let provider = "matrix-pi-anthropic";
            let config = Handle::new(
                check_text(
                    Scope::Device,
                    r#"schema = 1
[auth]
pinned_custody_allowed = ["matrix-pi-anthropic"]"#,
                    None,
                )
                .config
                .unwrap(),
            );
            store.use_device_config(config.clone()).unwrap();
            broker.watch_provider_custody(view).await.unwrap();
            let path = store
                .for_account(&account)
                .unwrap()
                .auth_watch_root()
                .join(provider);
            std::fs::create_dir_all(&path).unwrap();
            let sid = "sess-custody";
            let launch: StartSession = serde_json::from_value(serde_json::json!({
                "session_id": sid, "provider":provider, "provider_account_id":account,
                "provider_version":"fixture","provider_generation_digest":"fixture",
                "provider_auth_generation":1, "cwd":"/tmp","generation":"gen-1"
            }))
            .unwrap();
            broker.sessions.lock().insert(sid.into(), launch.clone());
            let (tx, mut rx) = mpsc::unbounded_channel();
            broker.install_controller(tx);
            let mut worker = Command::new("sleep")
                .arg("60")
                .env("ANTHROPIC_API_KEY", "fixture")
                .kill_on_drop(true)
                .process_group(0)
                .spawn()
                .unwrap();
            broker
                .direct_worker_pids
                .lock()
                .insert(sid.into(), worker.id().unwrap());
            config
                .reload(&check_text(Scope::Device, "schema = 1", None))
                .unwrap();
            assert!(store.require_custody(provider).is_err());
            let status = tokio::time::timeout(Duration::from_secs(20), worker.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(!status.success());
            // The owning reaper has not yet confirmed exit to the broker.
            assert!(path.exists());
            broker.direct_worker_pids.lock().remove(sid);
            tokio::time::timeout(Duration::from_secs(5), async {
                while path.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(matches!(rx.try_recv().unwrap(), Frame::Snapshot {worker}
                if worker.state == WorkerState::Exited && worker.exit_detail.as_deref() == Some("provider_custody_removed")));
            broker.ensure_session(launch).await;
            assert!(
                matches!(rx.try_recv().unwrap(), Frame::CommandAck {accepted:false, reason:Some(reason), ..}
                if reason == "provider_custody_removed")
            );
        }

        async fn native_quiesced(broker: &Broker, account: &ProviderAccountId, sid: &str) -> bool {
            broker
                .native_conversation_writer_quiesced(
                    "antigravity",
                    account,
                    sid,
                    "00000000-0000-4000-8000-000000000001",
                )
                .await
                .unwrap()
        }

        async fn assert_unconfirmed(broker: &Broker, account: &ProviderAccountId, sid: &str) {
            let store = &broker.args.provider_store;
            let before = store.account_worker_exit_current(sid).unwrap().unwrap();
            assert!(!before.tree_exited);
            assert!(!native_quiesced(broker, account, sid).await);
            assert!(
                broker
                    .account_workers_quiesced("antigravity", account)
                    .await
                    .is_err()
            );
            assert_eq!(
                store.account_worker_exit_current(sid).unwrap().unwrap(),
                before
            );
        }

        // Run the real systemd_exit parser, cgroup observation and journal
        // writer using a disposable systemctl fixture. Isolate PATH in a
        // subprocess rather than mutating other tests' process environment.
        async fn systemd_fixture(test: &str) -> Option<PathBuf> {
            const ROOT: &str = "COWBOY_ACCOUNT_FENCE_TEST_SYSTEMD_ROOT";
            if let Some(root) = std::env::var_os(ROOT) {
                return Some(root.into());
            }
            if !Path::new("/sys/fs/cgroup/cgroup.controllers").is_file() {
                return None;
            }
            let temp = tempfile::tempdir().unwrap();
            let script = temp.path().join("systemctl");
            std::fs::write(
                &script,
                r#"#!/bin/sh
set -eu
test "$1" = --user && test "$2" = show || exit 1
if [ "${4:-}" = -- ]; then
    shift 4
    printf '%s\n' "$#" >> "$COWBOY_ACCOUNT_FENCE_TEST_SYSTEMD_ROOT/batches"
    for unit in "$@"; do
        if [ -f "$COWBOY_ACCOUNT_FENCE_TEST_SYSTEMD_ROOT/$unit.show" ]; then
            cat "$COWBOY_ACCOUNT_FENCE_TEST_SYSTEMD_ROOT/$unit.show"
        else
            printf 'Id=%s\nLoadState=not-found\nActiveState=inactive\nJob=\n' "$unit"
        fi
        printf '\n'
    done
    exit 0
fi
file="$COWBOY_ACCOUNT_FENCE_TEST_SYSTEMD_ROOT/$3"
printf 'show\n' >> "$file.calls"
if [ -f "$file.pause" ]; then
    : > "$file.observed"
    while [ ! -f "$file.resume" ]; do sleep 0.01; done
fi
if [ -f "$file.show" ]; then
    cat "$file.show"
else
    printf 'Id=%s\nLoadState=not-found\nActiveState=inactive\nJob=\nInvocationID=\nControlGroup=\nEnvironment=\n' "$3"
fi
"#,
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
            let mut paths = vec![temp.path().to_owned()];
            paths.extend(std::env::split_paths(
                &std::env::var_os("PATH").unwrap_or_default(),
            ));
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!(
                        "machine_broker::account_unit::account_fence_tests::same_boot::{test}"
                    ),
                    "--nocapture",
                ])
                .env(ROOT, temp.path())
                .env("PATH", std::env::join_paths(paths).unwrap())
                .kill_on_drop(true)
                .output()
                .await
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            None
        }

        fn journal_collected_unit(
            broker: &Broker,
            account: &ProviderAccountId,
            sid: &str,
        ) -> SystemdWorker {
            let store = &broker.args.provider_store;
            let launch = store.begin_account_worker(sid, account).unwrap();
            // An old broker's stable unit name can differ from this broker's
            // name. Always observe the receipt's recorded incarnation too.
            let unit = format!("cowboy-exit-fixture-{}.service", uuid::Uuid::new_v4());
            let binding = SystemdWorker {
                cgroup: format!("/user.slice/{unit}"),
                unit,
                invocation: uuid::Uuid::new_v4(),
                boot: crate::boot_identity::current().unwrap().unwrap(),
            };
            assert!(
                !Path::new("/sys/fs/cgroup")
                    .join(&binding.cgroup[1..])
                    .exists()
            );
            store
                .bind_account_worker_systemd(sid, account, launch, binding.clone())
                .unwrap();
            binding
        }

        #[tokio::test]
        async fn stale_systemd_exit_requires_proof_and_unblocks_both_quiescence_checks() {
            let Some(root) = systemd_fixture(
                "stale_systemd_exit_requires_proof_and_unblocks_both_quiescence_checks",
            )
            .await
            else {
                return;
            };
            let (broker, account) = broker_fixture(&root, SpawnMode::SystemdUser);
            let store = &broker.args.provider_store;
            let sid = "sess-stale-writer";
            let binding = journal_collected_unit(&broker, &account, sid);
            let before = store.account_worker_exit_current(sid).unwrap().unwrap();
            assert_eq!(before.boot, Some(binding.boot));
            assert!(!before.tree_exited);

            let show = root.join(format!("{}.show", binding.unit));
            for (state, job) in [("active", ""), ("inactive", "1 start")] {
                std::fs::write(
                    &show,
                    format!(
                        "Id={}\nLoadState=loaded\nActiveState={state}\nJob={job}\nInvocationID={}\nControlGroup={}\nEnvironment=\n",
                        binding.unit, binding.invocation, binding.cgroup
                    ),
                )
                .unwrap();
                assert_unconfirmed(&broker, &account, sid).await;
            }
            // A partial systemctl response is not positive absence evidence.
            std::fs::write(&show, format!("Id={}\nLoadState=not-found\n", binding.unit)).unwrap();
            assert_unconfirmed(&broker, &account, sid).await;
            std::fs::remove_file(show).unwrap();

            // Even a collected unit must not settle a tracked owner.
            broker.awaiting_reconnect.lock().insert(sid.into());
            assert_unconfirmed(&broker, &account, sid).await;
            broker.awaiting_reconnect.lock().remove(sid);
            broker.launching.lock().insert(sid.into());
            assert_unconfirmed(&broker, &account, sid).await;
            broker.launching.lock().remove(sid);

            // Another durable account writer (not just the source session)
            // survives a broker restart without its reaper.
            assert!(native_quiesced(&broker, &account, "sess-deleted").await);
            let mut expected = before;
            expected.tree_exited = true;
            assert_eq!(
                store.account_worker_exit_current(sid).unwrap().unwrap(),
                expected
            );

            // Start with a second stale receipt to exercise account removal's
            // own quiescence path, not merely the already-settled journal.
            let other = "sess-account-removal";
            journal_collected_unit(&broker, &account, other);
            let mut expected = store.account_worker_exit_current(other).unwrap().unwrap();
            assert!(!expected.tree_exited);
            broker
                .account_workers_quiesced("antigravity", &account)
                .await
                .unwrap();
            expected.tree_exited = true;
            assert_eq!(
                store.account_worker_exit_current(other).unwrap().unwrap(),
                expected
            );

            // A collected-unit response alone is not proof if its recorded
            // cgroup is still populated. Use this test's own non-root cgroup
            // when exposed by the host/namespace; only inspect it, never
            // mutate it. The root itself is not a valid worker group.
            if let Some(tree) = crate::cgroup::own_cgroup()
                && tree != Path::new(crate::cgroup::CGROUP_ROOT)
                && let Some(unit) = tree.file_name().and_then(|name| name.to_str())
            {
                assert!(
                    std::fs::read_to_string(tree.join("cgroup.events"))
                        .unwrap()
                        .lines()
                        .any(|line| line == "populated 1")
                );
                let sid = "sess-populated";
                let launch = store.begin_account_worker(sid, &account).unwrap();
                store
                    .bind_account_worker_systemd(
                        sid,
                        &account,
                        launch,
                        SystemdWorker {
                            unit: unit.into(),
                            invocation: uuid::Uuid::new_v4(),
                            boot: binding.boot,
                            cgroup: format!(
                                "/{}",
                                tree.strip_prefix(crate::cgroup::CGROUP_ROOT)
                                    .unwrap()
                                    .display()
                            ),
                        },
                    )
                    .unwrap();
                assert_unconfirmed(&broker, &account, sid).await;
            }
        }

        /// An account keeps a receipt for every session it ever ran. One
        /// process for each of them cannot end within a purge attempt.
        #[tokio::test]
        async fn native_quiescence_asks_systemd_once_for_many_retired_sessions() {
            let Some(root) =
                systemd_fixture("native_quiescence_asks_systemd_once_for_many_retired_sessions")
                    .await
            else {
                return;
            };
            let (broker, account) = broker_fixture(&root, SpawnMode::SystemdUser);
            let store = &broker.args.provider_store;
            for index in 0..100 {
                let sid = format!("sess-retired-{index}");
                let launch = store.begin_account_worker(&sid, &account).unwrap();
                store
                    .record_account_worker_exit_current(&sid, &account, launch)
                    .unwrap();
            }
            let batches = || std::fs::read_to_string(root.join("batches")).unwrap_or_default();
            let processes = || {
                std::fs::read_dir(&root)
                    .unwrap()
                    .filter(|entry| {
                        let name = entry.as_ref().unwrap().file_name();
                        name.to_string_lossy().ends_with(".calls")
                    })
                    .count()
            };

            // A worker this broker owns answers without any process.
            let owner = "sess-retired-99";
            broker.launching.lock().insert(owner.into());
            assert!(!native_quiesced(&broker, &account, "sess-deleted").await);
            broker.launching.lock().remove(owner);
            assert_eq!((batches().as_str(), processes()), ("", 0));

            // 100 retired sessions and the deleted source session.
            assert!(native_quiesced(&broker, &account, "sess-deleted").await);
            assert_eq!((batches().as_str(), processes()), ("101\n", 0));

            // One active unit, or one that systemd does not name, is not quiet.
            let unit = broker.worker_service("sess-retired-50");
            let show = root.join(format!("{unit}.show"));
            for answer in [
                format!("Id={unit}\nLoadState=loaded\nActiveState=active\nJob=\n"),
                format!("Id={unit}\nLoadState=loaded\nActiveState=inactive\nJob=7 start\n"),
                String::new(),
            ] {
                std::fs::write(&show, answer).unwrap();
                assert!(!native_quiesced(&broker, &account, "sess-deleted").await);
            }
            std::fs::remove_file(show).unwrap();
            assert!(native_quiesced(&broker, &account, "sess-deleted").await);
        }

        #[tokio::test]
        async fn same_boot_exit_proof_cannot_overwrite_a_new_launch() {
            let Some(root) =
                systemd_fixture("same_boot_exit_proof_cannot_overwrite_a_new_launch").await
            else {
                return;
            };
            let (broker, account) = broker_fixture(&root, SpawnMode::SystemdUser);
            let store = &broker.args.provider_store;
            let sid = "sess-racing";
            let binding = journal_collected_unit(&broker, &account, sid);
            let before = store.account_worker_exit_current(sid).unwrap().unwrap();
            let fixture = |suffix: &str| root.join(format!("{}.{suffix}", binding.unit));
            std::fs::write(fixture("pause"), "").unwrap();
            let check = tokio::spawn({
                let broker = Arc::clone(&broker);
                let account = account.clone();
                async move { native_quiesced(&broker, &account, sid).await }
            });
            // Stop the observer after it has read the old launch ID, before
            // either systemd or cgroup evidence can settle the receipt.
            tokio::time::timeout(Duration::from_secs(5), async {
                while !fixture("observed").exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            store
                .record_account_worker_exit_current(sid, &account, before.launch)
                .unwrap();
            let new_launch = store.begin_account_worker(sid, &account).unwrap();
            let replacement = store.account_worker_exit_current(sid).unwrap().unwrap();
            assert_eq!(replacement.launch, new_launch);
            assert_ne!(new_launch, before.launch);
            assert!(!replacement.tree_exited);
            std::fs::write(fixture("resume"), "").unwrap();
            assert!(!check.await.unwrap());
            // Both unit observations must have completed (not a timeout):
            // the stale proof was refused by the launch-ID check.
            assert_eq!(
                std::fs::read_to_string(fixture("calls"))
                    .unwrap()
                    .lines()
                    .count(),
                2
            );
            assert_eq!(
                store.account_worker_exit_current(sid).unwrap().unwrap(),
                replacement
            );
        }

        #[tokio::test]
        async fn direct_reconciliation_needs_retired_launcher_and_containment() {
            if !Path::new("/sys/fs/cgroup/cgroup.controllers").is_file() {
                return;
            }
            let temp = tempfile::tempdir().unwrap();
            let (broker, account) = broker_fixture(temp.path(), SpawnMode::Direct);
            let store = &broker.args.provider_store;
            let sid = "sess-direct";
            let launch: StartSession = serde_json::from_value(serde_json::json!({
                "session_id": sid,
                "provider": "antigravity",
                "provider_version": "fixture",
                "provider_generation_digest": "fixture",
                "provider_account_id": account,
                "provider_auth_generation": 1,
                "cwd": "/tmp",
                "generation": "gen-1"
            }))
            .unwrap();
            let owner = crate::cgroup::ProcessOwner::current().unwrap();
            let cgroup_root = Path::new(crate::cgroup::CGROUP_ROOT);
            let root_metadata = std::fs::metadata(cgroup_root).unwrap();
            // Synthetic identity for an already-collected Direct cgroup in
            // the real cgroupfs view; no delegated writes are needed.
            let tree = crate::cgroup::ContainmentIdentity {
                owner: owner.clone(),
                directory: cgroup_root.join(format!("agent-contained-{}", uuid::Uuid::new_v4())),
                device: root_metadata.dev(),
                inode: 1,
                root_inode: Some(root_metadata.ino()),
            };
            assert!(!tree.directory.exists());
            store
                .begin_contained_account_worker(&launch, Some(&tree))
                .unwrap();
            assert_unconfirmed(&broker, &account, sid).await;

            let mut retired = owner;
            retired.start += 1; // Same namespace/PID, different process lifetime.
            assert!(retired.exited().unwrap());
            let mut unknown_namespace = retired.clone();
            unknown_namespace.pid_namespace = None;
            store.set_worker_launcher_for_test(sid, unknown_namespace);
            assert_unconfirmed(&broker, &account, sid).await;

            store.set_worker_launcher_for_test(sid, retired);
            broker.direct_worker_trees.lock().insert(sid.into());
            assert_unconfirmed(&broker, &account, sid).await;
            broker.direct_worker_trees.lock().remove(sid);
            let mut expected = store.account_worker_exit_current(sid).unwrap().unwrap();
            assert!(native_quiesced(&broker, &account, sid).await);
            expected.tree_exited = true;
            assert_eq!(
                store.account_worker_exit_current(sid).unwrap().unwrap(),
                expected
            );

            // The original broker's death is not enough for a legacy Direct
            // receipt lacking any durable descendant-containment identity.
            let legacy = "sess-legacy-direct";
            store.begin_account_worker(legacy, &account).unwrap();
            store.retire_unbound_worker_launcher_for_test(legacy);
            assert_unconfirmed(&broker, &account, legacy).await;
        }
    }

    #[tokio::test]
    async fn stop_account_sessions_stops_only_matching_account_workers() {
        let view = DurableStateView::default();
        let target_account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let other_account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        // Fails closed before a broker attaches.
        assert!(
            view.stop_account_sessions("antigravity", &target_account)
                .await
                .is_err()
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let store = MachinePluginStore::new_for_account_fence_test(dir.path());
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: dir.path().join("broker.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::new(store),
            worktree_root: dir.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        view.attach(&broker);

        let mut target_cmd = Command::new("sleep");
        target_cmd.arg("60").kill_on_drop(true).process_group(0);
        let mut target_child = target_cmd.spawn().expect("spawn target sleep");
        let mut other_cmd = Command::new("sleep");
        other_cmd.arg("60").kill_on_drop(true).process_group(0);
        let mut other_child = other_cmd.spawn().expect("spawn other sleep");
        let target_pid = target_child.id().expect("target pid");
        let other_pid = other_child.id().expect("other pid");
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-target".into(), target_pid);
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-other".into(), other_pid);

        let make_launch =
            |id: &str, account: &crate::provider_account::ProviderAccountId| -> StartSession {
                serde_json::from_value(serde_json::json!({
                    "session_id": id,
                    "provider": "antigravity",
                    "provider_account_id": account.as_str(),
                    "provider_version": "0.2.44",
                    "provider_generation_digest": "sha256:4e4bf3eb",
                    "provider_auth_generation": 1,
                    "cwd": "/tmp",
                    "generation": "gen-1"
                }))
                .unwrap()
            };
        broker.sessions.lock().insert(
            "sess-target".into(),
            make_launch("sess-target", &target_account),
        );
        broker.sessions.lock().insert(
            "sess-other".into(),
            make_launch("sess-other", &other_account),
        );

        // Mirror spawn_worker's exit monitor: remove PID entry once the child is reaped.
        let pids = Arc::clone(&broker.direct_worker_pids);
        let reap = tokio::spawn(async move {
            let status = target_child.wait().await;
            pids.lock().remove("sess-target");
            status
        });
        let stopped = view
            .stop_account_sessions("antigravity", &target_account)
            .await
            .expect("stop target account sessions");
        assert_eq!(stopped, vec!["sess-target".to_owned()]);
        let _ = reap.await;
        assert!(!broker.direct_worker_pids.lock().contains_key("sess-target"));
        assert!(broker.direct_worker_pids.lock().contains_key("sess-other"));
        assert!(other_child.try_wait().expect("other try_wait").is_none());
        // M11: account fence stop never queues WorkerCommand::Stop into pending_commands
        // and never installs a session cancellation marker.
        assert!(
            !broker
                .pending_commands
                .lock()
                .get("sess-target")
                .is_some_and(|q| q.iter().any(|c| matches!(c, WorkerCommand::Stop { .. })))
        );
        assert!(!broker.cancelled_sessions.lock().contains("sess-target"));
        let _ = other_child.kill().await;
    }

    #[tokio::test]
    async fn stop_account_sessions_discovers_durable_exits_attempts_all_and_never_cancels() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(dir.path()));
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: dir.path().join("broker.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::clone(&store),
            worktree_root: dir.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let make_launch = |id: &str| -> StartSession {
            serde_json::from_value(serde_json::json!({
                "session_id": id,
                "provider": "antigravity",
                "provider_account_id": account.as_str(),
                "provider_version": "0.2.44",
                "provider_generation_digest": "sha256:4e4bf3eb",
                "provider_auth_generation": 1,
                "cwd": "/tmp",
                "generation": "gen-1"
            }))
            .unwrap()
        };

        // H2: Disconnected worker exists ONLY in durable WorkerExit journal (not in
        // `broker.sessions` or `broker.workers`), with unconfirmed `!tree_exited`.
        let orphan_launch = store
            .begin_bound_account_worker(&make_launch("sess-orphan-a"))
            .unwrap();
        // Second live worker in broker maps must STILL be stopped even though sess-orphan-a fails!
        let mut live_cmd = Command::new("sleep");
        live_cmd.arg("60").kill_on_drop(true).process_group(0);
        let mut live_child = live_cmd.spawn().expect("spawn live sleep");
        let live_pid = live_child.id().expect("live pid");
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-live-b".into(), live_pid);
        broker
            .sessions
            .lock()
            .insert("sess-live-b".into(), make_launch("sess-live-b"));
        // Seed a stale queued Stop on sess-live-b to ensure M11 cleans it up after exit.
        broker
            .pending_commands
            .lock()
            .entry("sess-live-b".into())
            .or_default()
            .push_back(WorkerCommand::Stop {
                command_id: "stale-stop".into(),
            });
        let pids = Arc::clone(&broker.direct_worker_pids);
        let reap = tokio::spawn(async move {
            let status = live_child.wait().await;
            pids.lock().remove("sess-live-b");
            status
        });

        // Stop fails because sess-orphan-a has `!tree_exited`, yet sess-live-b WAS stopped!
        let err = broker
            .stop_account_sessions("antigravity", &account)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("sess-orphan-a"), "{err}");
        let _ = reap.await;
        assert!(!broker.direct_worker_pids.lock().contains_key("sess-live-b"));
        // M11: neither session was polluted into cancelled_sessions, and stale Stop was retired.
        assert!(!broker.cancelled_sessions.lock().contains("sess-orphan-a"));
        assert!(!broker.cancelled_sessions.lock().contains("sess-live-b"));
        assert!(
            broker
                .pending_commands
                .lock()
                .get("sess-live-b")
                .is_none_or(|q| q.is_empty())
        );

        // Once sess-orphan-a's durable exit is recorded, stop & quiescence succeed.
        store
            .record_account_worker_exit_current("sess-orphan-a", &account, orphan_launch)
            .unwrap();
        broker
            .stop_account_sessions("antigravity", &account)
            .await
            .unwrap();
        broker
            .account_workers_quiesced("antigravity", &account)
            .await
            .unwrap();

        // H3: Fencing the account rejects final worker launch admission under auth_candidates.
        store
            .account_sandbox_fence(&crate::provider_account::AccountFenceRequest {
                operation_id: "op-fence-h3".into(),
                provider_id: "antigravity".into(),
                account_id: account.clone(),
                action: crate::provider_account::AccountFenceAction::Stop,
                revision: Some(1),
            })
            .unwrap();
        let blocked = store
            .begin_bound_account_worker(&make_launch("sess-after-fence"))
            .unwrap_err()
            .to_string();
        assert!(blocked.contains("fenced"), "{blocked}");
    }

    #[tokio::test]
    async fn partial_exit_file_is_ignored_and_corrupt_receipt_does_not_abort_live_stop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(dir.path()));
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: dir.path().join("broker.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::clone(&store),
            worktree_root: dir.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let launch: StartSession = serde_json::from_value(serde_json::json!({
            "session_id": "sess-live-r2h6",
            "provider": "antigravity",
            "provider_account_id": account.as_str(),
            "provider_version": "0.2.44",
            "provider_generation_digest": "sha256:4e4bf3eb",
            "provider_auth_generation": 1,
            "cwd": "/tmp",
            "generation": "gen-1"
        }))
        .unwrap();

        // Seed an interrupted atomic_write `.partial` temp file in session-account-worker-exits.
        let exits_dir = dir
            .path()
            .join("provider-auth/session-account-worker-exits");
        std::fs::create_dir_all(&exits_dir).unwrap();
        std::fs::write(exits_dir.join(".deadbeef.12345.1.partial"), b"half-written").unwrap();
        broker
            .account_workers_quiesced("antigravity", &account)
            .await
            .unwrap();

        // Seed a corrupt unrelated receipt AND a live worker for this account.
        std::fs::write(exits_dir.join("corrupt-entry"), b"not-json").unwrap();
        let mut live_cmd = Command::new("sleep");
        live_cmd.arg("60").kill_on_drop(true).process_group(0);
        let mut live_child = live_cmd.spawn().expect("spawn live sleep");
        let live_pid = live_child.id().expect("live pid");
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-live-r2h6".into(), live_pid);
        broker
            .sessions
            .lock()
            .insert("sess-live-r2h6".into(), launch);
        let pids = Arc::clone(&broker.direct_worker_pids);
        let reap = tokio::spawn(async move {
            let status = live_child.wait().await;
            pids.lock().remove("sess-live-r2h6");
            status
        });

        // R2-H6: stop_account_sessions STILL terminates the live worker, then fails closed
        // because of the corrupt receipt!
        let err = broker
            .stop_account_sessions("antigravity", &account)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("corrupt-entry"), "{err}");
        let _ = reap.await;
        assert!(
            !broker
                .direct_worker_pids
                .lock()
                .contains_key("sess-live-r2h6")
        );
        assert!(
            broker
                .account_workers_quiesced("antigravity", &account)
                .await
                .is_err()
        );

        // R3-M4: Even when a live worker's OWN durable exit receipt is corrupt,
        // stop_account_sessions must STILL terminate that live worker before returning Err.
        std::fs::remove_file(exits_dir.join("corrupt-entry")).unwrap();
        let own_launch: StartSession = serde_json::from_value(serde_json::json!({
            "session_id": "sess-own-corrupt",
            "provider": "antigravity",
            "provider_account_id": account.as_str(),
            "provider_version": "0.2.44",
            "provider_generation_digest": "sha256:4e4bf3eb",
            "provider_auth_generation": 1,
            "cwd": "/tmp",
            "generation": "gen-1"
        }))
        .unwrap();
        let _ = store.begin_bound_account_worker(&own_launch).unwrap();
        let own_receipt = std::fs::read_dir(&exits_dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| !p.file_name().unwrap().to_string_lossy().starts_with('.'))
            .expect("own worker exit receipt");
        std::fs::write(&own_receipt, b"corrupt-own-receipt").unwrap();

        let mut own_cmd = Command::new("sleep");
        own_cmd.arg("60").kill_on_drop(true).process_group(0);
        let mut own_child = own_cmd.spawn().expect("spawn own-corrupt sleep");
        let own_pid = own_child.id().expect("own pid");
        broker
            .direct_worker_pids
            .lock()
            .insert("sess-own-corrupt".into(), own_pid);
        broker
            .sessions
            .lock()
            .insert("sess-own-corrupt".into(), own_launch);
        let pids2 = Arc::clone(&broker.direct_worker_pids);
        let reap2 = tokio::spawn(async move {
            let status = own_child.wait().await;
            pids2.lock().remove("sess-own-corrupt");
            status
        });
        assert!(
            broker
                .stop_account_sessions("antigravity", &account)
                .await
                .is_err()
        );
        let _ = reap2.await;
        assert!(
            !broker
                .direct_worker_pids
                .lock()
                .contains_key("sess-own-corrupt")
        );
    }
    #[tokio::test]
    async fn native_conversation_writer_quiesced_blocks_live_or_unconfirmed_exit_then_allows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(dir.path()));
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: dir.path().join("broker.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::clone(&store),
            worktree_root: dir.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let view = DurableStateView::default();
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();

        // Fails closed (busy) before broker is attached.
        assert!(
            !view
                .native_conversation_writer_quiesced("antigravity", &account, "sess-1", &conv_id)
                .await
                .unwrap()
        );
        view.attach(&broker);

        // Unconfirmed account_worker_exit (`tree_exited == false`) blocks purge.
        let launch_id = store.begin_account_worker("sess-1", &account).unwrap();
        assert!(
            !view
                .native_conversation_writer_quiesced("antigravity", &account, "sess-1", &conv_id)
                .await
                .unwrap()
        );

        // Once durable tree exit is recorded, quiescence succeeds.
        store
            .record_account_worker_exit_current("sess-1", &account, launch_id)
            .unwrap();
        assert!(
            view.native_conversation_writer_quiesced("antigravity", &account, "sess-1", &conv_id)
                .await
                .unwrap()
        );

        // Another live session holding the same conversation ID blocks purge.
        broker.sessions.lock().insert(
            "sess-2".to_owned(),
            StartSession {
                account_scope: None,
                agent_no: None,
                session_id: "sess-2".to_owned(),
                provider: "antigravity".to_owned(),
                provider_version: String::new(),
                provider_generation_digest: String::new(),
                provider_account_id: account.clone(),
                provider_auth_generation: None,
                provider_credential_auth_generation: None,
                provider_behavior: None,
                cwd: "/tmp".to_owned(),
                agent_session_id: Some(conv_id.clone()),
                system: false,
                context_window: None,
                auto_compact_token_limit: None,
                cache_protection: None,
                generation: String::new(),
                fallback_for: None,
                adopt_only: false,
                execution_binding: None,
                extensions: None,
                mcp_plan: None,
                native_fork: None,
                subagent_policy: None,
                swarm_policy: None,
                workflow_agent_policy: None,
                delegation_launch: None,
                initial_config_preferences: None,
            },
        );
        assert!(
            !view
                .native_conversation_writer_quiesced("antigravity", &account, "sess-1", &conv_id)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn native_conversation_writer_quiesced_blocks_unconfirmed_other_session_after_restart_and_purge_guard_blocks_admission()
     {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(dir.path()));
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: dir.path().join("broker.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::clone(&store),
            worktree_root: dir.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let view = DurableStateView::default();
        view.attach(&broker);
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();

        // H6: Broker maps are empty (simulating restart), source session exited,
        // but a second account session has an unconfirmed durable worker-exit journal.
        let src_launch = store.begin_account_worker("sess-source", &account).unwrap();
        store
            .record_account_worker_exit_current("sess-source", &account, src_launch)
            .unwrap();
        let other_launch = store.begin_account_worker("sess-other", &account).unwrap();
        assert!(
            !view
                .native_conversation_writer_quiesced(
                    "antigravity",
                    &account,
                    "sess-source",
                    &conv_id
                )
                .await
                .unwrap(),
            "surviving second worker without durable exit proof must block purge"
        );
        // Once the second worker records durable exit, quiescence succeeds.
        store
            .record_account_worker_exit_current("sess-other", &account, other_launch)
            .unwrap();
        assert!(
            view.native_conversation_writer_quiesced(
                "antigravity",
                &account,
                "sess-source",
                &conv_id
            )
            .await
            .unwrap()
        );

        // H5: While NativePurgeGuard is held, broker refuses both ensure/adopt and worker reconnect.
        let guard = store.acquire_native_purge_guard(&account);
        let (ctrl_tx, mut ctrl_rx) = tokio::sync::mpsc::unbounded_channel();
        broker.install_controller(ctrl_tx);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let launch = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-adopt".to_owned(),
            provider: "antigravity".to_owned(),
            provider_version: "0.2.52".into(),
            provider_generation_digest: "sha256:currentgen".into(),
            provider_account_id: account.clone(),
            provider_auth_generation: Some(2),
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/tmp".to_owned(),
            agent_session_id: Some(conv_id.clone()),
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: String::new(),
            fallback_for: None,
            adopt_only: true,
            execution_binding: None,
            extensions: None,
            mcp_plan: None,
            native_fork: None,
            subagent_policy: None,
            swarm_policy: None,
            workflow_agent_policy: None,
            delegation_launch: None,
            initial_config_preferences: None,
        };
        broker.ensure_session(launch.clone()).await;
        assert!(matches!(
            ctrl_rx.try_recv().unwrap(),
            Frame::CommandAck { accepted: false, reason: Some(reason), .. }
                if reason == "account_purge_in_progress"
        ));
        assert!(
            !broker.sessions.lock().contains_key("sess-adopt"),
            "adopt_only session must not be declared during active native purge"
        );
        // Reconnect for a session known in durable exit journal must also fail while guard is held.
        // Drop guard first to open a new worker launch, then re-acquire guard and reject reconnect.
        assert_eq!(
            store
                .begin_bound_account_worker(&launch)
                .unwrap_err()
                .to_string(),
            "account_purge_in_progress"
        );
        drop(guard);
        let launch_id = store.begin_bound_account_worker(&launch).unwrap();
        store
            .record_account_worker_exit_current(&launch.session_id, &account, launch_id)
            .unwrap();
        // This fixture has no installed Provider/auth generation. Retry the
        // final declaration admission once its unrelated binding checks pass.
        broker.admit_adopt_only_ensure(launch, None).await;
        assert!(broker.sessions.lock().contains_key("sess-adopt"));
        assert!(matches!(
            ctrl_rx.try_recv().unwrap(),
            Frame::CommandAck { accepted: true, .. }
        ));
        let reconnect_launch = store
            .begin_account_worker("sess-reconnect", &account)
            .unwrap();
        let guard2 = store.acquire_native_purge_guard(&account);
        let reg_err = broker
            .register_worker(WorkerRegistration {
                session_id: "sess-reconnect".to_owned(),
                epoch: "e1".to_owned(),
                generation: "g1".to_owned(),
                executable: None,
                fallback_for: None,
                connection_id: 1,
                tx,
            })
            .unwrap_err();
        assert!(
            reg_err.to_string().contains("account_purge_in_progress"),
            "unexpected reconnect error: {reg_err:#}"
        );
        drop(guard2);
        store
            .record_account_worker_exit_current("sess-reconnect", &account, reconnect_launch)
            .unwrap();
    }

    #[tokio::test]
    async fn dormant_stopped_declaration_for_unrelated_conversation_does_not_block_gc() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(dir.path()));
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: dir.path().join("broker.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::clone(&store),
            worktree_root: dir.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let view = DurableStateView::default();
        view.attach(&broker);
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let target_conv = uuid::Uuid::new_v4().to_string();
        let other_conv = uuid::Uuid::new_v4().to_string();

        // Simulate an account stop that retained a dormant launch declaration
        // after confirming worker tree exit for an UNRELATED conversation.
        let mut dormant = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-dormant".to_owned(),
            provider: "antigravity".to_owned(),
            provider_version: "0.2.52".to_owned(),
            provider_generation_digest: "sha256:currentgen".to_owned(),
            provider_account_id: account.clone(),
            provider_auth_generation: Some(2),
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/tmp".to_owned(),
            agent_session_id: Some(other_conv),
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: "worker".to_owned(),
            fallback_for: None,
            adopt_only: false,
            execution_binding: None,
            extensions: None,
            mcp_plan: None,
            native_fork: None,
            subagent_policy: None,
            swarm_policy: None,
            workflow_agent_policy: None,
            delegation_launch: None,
            initial_config_preferences: None,
        };
        // R4-F9: A binding-less non-unlaunched exit receipt must fail closed.
        let mut legacy_decl = dormant.clone();
        legacy_decl.session_id = "sess-dormant-legacy".to_owned();
        broker
            .sessions
            .lock()
            .insert("sess-dormant-legacy".to_owned(), legacy_decl);
        let legacy_launch = store
            .begin_account_worker("sess-dormant-legacy", &account)
            .unwrap();
        store
            .record_account_worker_exit_current("sess-dormant-legacy", &account, legacy_launch)
            .unwrap();
        assert!(
            !view
                .native_conversation_writer_quiesced(
                    "antigravity",
                    &account,
                    "sess-deleted",
                    &target_conv
                )
                .await
                .unwrap(),
            "R4-F9: binding-less exit receipt must not satisfy retained declaration"
        );
        broker.sessions.lock().remove("sess-dormant-legacy");

        // R4-F9: A receipt for an unrelated prior generation must also fail closed.
        let mut prior_decl = dormant.clone();
        prior_decl.session_id = "sess-dormant-prior".to_owned();
        broker
            .sessions
            .lock()
            .insert("sess-dormant-prior".to_owned(), prior_decl.clone());
        let mut prior = prior_decl;
        prior.provider_version = "0.2.50".to_owned();
        prior.provider_generation_digest = "sha256:oldgen".to_owned();
        prior.provider_auth_generation = Some(1);
        let prior_launch = store.begin_bound_account_worker(&prior).unwrap();
        store
            .record_account_worker_exit_current("sess-dormant-prior", &account, prior_launch)
            .unwrap();
        assert!(
            !view
                .native_conversation_writer_quiesced(
                    "antigravity",
                    &account,
                    "sess-deleted",
                    &target_conv
                )
                .await
                .unwrap(),
            "R4-F9: exit receipt for an unrelated prior binding must fail closed"
        );
        broker.sessions.lock().remove("sess-dormant-prior");

        // Exact matching bound exit receipt proves the retained declaration exited.
        broker
            .sessions
            .lock()
            .insert("sess-dormant".to_owned(), dormant.clone());
        let other_launch = store.begin_bound_account_worker(&dormant).unwrap();
        store
            .record_account_worker_exit_current("sess-dormant", &account, other_launch)
            .unwrap();
        assert!(
            view.native_conversation_writer_quiesced(
                "antigravity",
                &account,
                "sess-deleted",
                &target_conv
            )
            .await
            .unwrap(),
            "dormant stopped declaration for an unrelated conversation with matching bound exit receipt must not indefinitely block GC"
        );

        // R3-F10: A retained dormant declaration WITHOUT any durable worker-exit
        // receipt (e.g. lost launch journal) MUST fail closed and defer GC.
        let mut unproved = dormant.clone();
        unproved.session_id = "sess-dormant-no-receipt".to_owned();
        broker
            .sessions
            .lock()
            .insert("sess-dormant-no-receipt".to_owned(), unproved);
        assert!(
            !view
                .native_conversation_writer_quiesced(
                    "antigravity",
                    &account,
                    "sess-deleted",
                    &target_conv
                )
                .await
                .unwrap(),
            "R3-F10: retained declaration lacking confirmed worker-exit receipt must defer GC"
        );
        broker.sessions.lock().remove("sess-dormant-no-receipt");

        // If a dormant declaration explicitly pins the target conversation ID,
        // GC must still defer.
        dormant.agent_session_id = Some(target_conv.clone());
        broker
            .sessions
            .lock()
            .insert("sess-dormant".to_owned(), dormant);
        assert!(
            !view
                .native_conversation_writer_quiesced(
                    "antigravity",
                    &account,
                    "sess-deleted",
                    &target_conv
                )
                .await
                .unwrap(),
            "dormant declaration explicitly pinning target conversation must still block GC"
        );
    }

    #[tokio::test]
    async fn reset_session_acquires_account_fence_gate_before_mutating_session_state() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(MachinePluginStore::new_for_account_fence_test(dir.path()));
        let broker = Arc::new(Broker::new(MachineBrokerArgs {
            socket: dir.path().join("broker.sock"),
            worker_command: PathBuf::from("false"),
            desired_generation: String::new(),
            spawn_mode: SpawnMode::Direct,
            worker_environment: BTreeMap::new(),
            provider_store: Arc::clone(&store),
            worktree_root: dir.path().join("worktrees").into(),
            configured_workspaces: None,
            worker_ready_timeout: Duration::from_secs(1),
            call_context_root: None,
            memory_relay: None,
            host_ipv4_only_egress: None,
        }));
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let launch = StartSession {
            account_scope: None,
            agent_no: None,
            session_id: "sess-reset-fenced".to_owned(),
            provider: "antigravity".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: account.clone(),
            provider_auth_generation: None,
            provider_credential_auth_generation: None,
            provider_behavior: None,
            cwd: "/tmp".to_owned(),
            agent_session_id: None,
            system: false,
            context_window: None,
            auto_compact_token_limit: None,
            cache_protection: None,
            generation: String::new(),
            fallback_for: None,
            adopt_only: false,
            execution_binding: None,
            extensions: None,
            mcp_plan: None,
            native_fork: None,
            subagent_policy: None,
            swarm_policy: None,
            workflow_agent_policy: None,
            delegation_launch: None,
            initial_config_preferences: None,
        };
        broker
            .sessions
            .lock()
            .insert("sess-reset-fenced".to_owned(), launch.clone());

        // Hold the account fence gate and arm NativePurgeGuard (as an active
        // native conversation purge does). `reset_session` must wait on the
        // account fence gate BEFORE touching `sessions` or `cancelled_sessions`,
        // so it can never be stranded halfway through reset!
        let account_gate = store.lock_account_fence_gate(&account).await;
        let purge_guard = store.acquire_native_purge_guard(&account);
        let broker_task = Arc::clone(&broker);
        let reset_task = tokio::spawn(async move {
            broker_task
                .reset_session(launch, "reset-r3f3".to_owned())
                .await;
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !reset_task.is_finished(),
            "R3-F3: reset_session must block on lock_account_fence_gate while a purge holds it"
        );
        assert!(
            broker.sessions.lock().contains_key("sess-reset-fenced"),
            "R3-F3: declaration must stay intact while waiting for account fence gate"
        );
        assert!(
            !broker
                .cancelled_sessions
                .lock()
                .contains("sess-reset-fenced"),
            "R3-F3: cancellation tombstone must not be set while waiting for account fence gate"
        );

        // Even if the purge guard is still held when the gate releases, reset
        // rejects cleanly BEFORE removing the declaration or tombstoning.
        drop(account_gate);
        reset_task.await.expect("reset task completed");
        assert!(
            broker.sessions.lock().contains_key("sess-reset-fenced"),
            "R3-F3: reset rejected by active purge must preserve existing declaration"
        );
        assert!(
            !broker
                .cancelled_sessions
                .lock()
                .contains("sess-reset-fenced"),
            "R3-F3: reset rejected by active purge must not strand cancellation tombstone"
        );
        drop(purge_guard);
    }
}

mod serialized;
pub(super) use serialized::reconcile_admissions;
