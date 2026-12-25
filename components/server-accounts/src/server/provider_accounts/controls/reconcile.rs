//! The account-controls reconciler: applies backend signals from governed
//! sessions' turn endings, records uncertain effects the workers report, and
//! delivers pending Machine fences and logouts. It runs at Controller start,
//! then every few seconds; every step is idempotent.
use super::*;
use crate::remote_runtime::turn_end::TurnEnd;

pub(super) const TICK: std::time::Duration = std::time::Duration::from_secs(3);

pub fn start(state: &Arc<AppState>) {
    // Before the dispatcher and any Machine: whatever a restart left waiting
    // starts in turn.
    if let Some(controls) = of(state) {
        let now = controls.env.now_ms();
        let brake = controls.cache.crash_brake.get();
        if let Some(brake) = brake {
            brake.begin(now, &state.hub.session_list());
        }
        for pace in controls.cache.claude_paces.both() {
            pace.begin(now, brake.map(super::crash_brake::Brake::until));
        }
    }
    // Every launch, revive, reset, reload and replacement of a governed
    // session's worker passes the account gate (`Supervisor::start_session`).
    let gate = Arc::downgrade(state);
    state.supervisor.set_launch_gate(Arc::new(move |session| {
        let state = gate.upgrade().ok_or("Controller is stopping")?;
        let Some(info) = state.hub.session_info(session) else {
            return Ok(());
        };
        let meta = &info.meta;
        if let Some(package) = state.provider_catalog.package(
            &meta.provider,
            &meta.provider_version,
            &meta.provider_generation_digest,
        ) && package.manifest.runtime.execution_required
        {
            let target = meta
                .execution_binding
                .as_ref()
                .and_then(|binding| binding.for_runtime(&meta.machine_id, &meta.cwd).ok());
            package.manifest.runtime.check_execution_target(
                &meta.machine_id,
                target.as_ref().map(|b| b.environment.machine_id.as_str()),
            )?;
        }
        revival_gate(&state, &info.meta)?;
        // A named portable account's idle renewal holds its launches.
        match super::super::usage::launch_hold(&state, &info.meta) {
            Some(hold) => Err(hold),
            None => Ok(()),
        }
    }));
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            let Some(state) = weak.upgrade() else { return };
            if *state.shutdown.borrow() {
                return;
            }
            if let Some(controls) = of(&state) {
                drop(state);
                controls.tick().await;
            } else {
                drop(state);
            }
            tokio::time::sleep(TICK).await;
        }
    });
}

/// The listener a runtime calls with every turn ending: a governed
/// session's ending moves its account to the state the proxy's structured
/// result names (a backend signal; nothing is settled by it).
pub fn turn_end_listener(state: &Arc<AppState>) -> crate::remote_runtime::turn_end::Listener {
    let weak = Arc::downgrade(state);
    Arc::new(move |end: TurnEnd| {
        let Some(state) = weak.upgrade() else { return };
        let Some(meta) = state
            .hub
            .session_info(&end.session_id)
            .map(|info| info.meta)
            .filter(|meta| crate::provider_account::named_only(&meta.provider))
        else {
            return;
        };
        let Some(transition) =
            policy::signal_transition(&policy::classify_stop_reason(&end.stop_reason))
        else {
            return;
        };
        let Some(controls) = of(&state) else { return };
        drop(state);
        // Registered before this listener returns (before the turn ending
        // is acknowledged): the account's next dispatch or revival waits
        // until the signal is committed.
        controls.begin_signal(&meta);
        let turn_model = end.model;
        tokio::spawn(async move {
            controls
                .signal(&meta, &transition, turn_model.as_deref())
                .await;
        });
    })
}

impl Controls {
    pub fn begin_signal(&self, meta: &SessionMeta) {
        *self
            .cache
            .pending_signals
            .lock()
            .entry(meta.provider_account_id.as_str().to_owned())
            .or_default() += 1;
    }

    /// Apply one backend signal of `meta`'s account, registered by
    /// [`Self::begin_signal`]. A store failure is retried until the signal
    /// commits; the account stays parked meanwhile.
    pub async fn signal(
        &self,
        meta: &SessionMeta,
        transition: &policy::Transition,
        turn_model: Option<&str>,
    ) {
        let account = meta.provider_account_id.as_str().to_owned();
        if !meta.provider_account_id.is_default() {
            let owner = meta.owner_user_id.clone().unwrap_or_default();
            let shown = transition.state.stops_scheduled_resets();
            let transition = self.scope_rate_limit(meta, transition, turn_model).await;
            while let Err(error) = self
                .raise(&account, &owner, &meta.provider, &transition)
                .await
            {
                tracing::warn!(
                    account,
                    session = %meta.id,
                    error,
                    "recording an account's backend signal failed; retrying"
                );
                tokio::time::sleep(TICK).await;
            }
            if shown {
                self.env.account_changed(&owner);
            }
        }
        self.end_signal(&account);
    }

    pub(super) fn end_signal(&self, account: &str) {
        let mut pending = self.cache.pending_signals.lock();
        if let Some(count) = pending.get_mut(account) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                pending.remove(account);
            }
        }
    }

    /// A rate limit of `meta`'s turn holds for the quota group of the
    /// turn-bound effective model captured at prompt dispatch (`turn_model`),
    /// falling back conservatively to account-wide (`None`) when unknown or
    /// unconfirmed (`docs/antigravity-d3-background-commands.md` §7.2).
    async fn scope_rate_limit(
        &self,
        meta: &SessionMeta,
        transition: &policy::Transition,
        turn_model: Option<&str>,
    ) -> policy::Transition {
        let mut scoped = transition.clone();
        if transition.state != AccountState::RateLimited {
            return scoped;
        }
        let group = turn_model.and_then(policy::quota_group);
        scoped.reason = policy::rate_limit_reason(group);
        if let Some(group) = group {
            scoped.until_ms = self
                .group_reset_ms(
                    meta.owner_user_id.clone().unwrap_or_default(),
                    &meta.provider_account_id,
                    group,
                )
                .await;
        }
        scoped
    }

    /// When `group`'s exhausted quota windows of `account` reset, from the
    /// account's last usage observation.
    pub(super) async fn group_reset_ms(
        &self,
        owner: String,
        account: &ProviderAccountId,
        group: &str,
    ) -> Option<i64> {
        let limits = self.env.rate_limits(owner, account.clone()).await?;
        policy::group_reset_ms(&limits, group, self.env.now_ms())
    }

    /// One reconciliation pass: deliver fences and logouts.
    pub async fn tick(&self) {
        self.hold_restored().await;
        if self.refresh().await.is_err() {
            return;
        }
        if self.cache.rows_lost.load(Ordering::Acquire) {
            let _write = self.cache.writes.lock().await;
            // If this fails the known records still count, and the stops below
            // must go out all the same. The next pass tries again.
            if self.put_back(None).await.is_ok() {
                let _ = self.refresh().await;
            }
        }
        self.release_renewed_logins().await;
        self.close_stop_fences().await;
        self.run_fences();
        self.run_logouts();
    }

    /// A stopped account's fence list is computed when its state is
    /// written; a Machine that gained the account concurrently (a first
    /// sign-in racing the block) is missing from it. Every pass adds a stop
    /// fence of the current revision for such a Machine.
    pub async fn close_stop_fences(&self) {
        let stopped: Vec<Control> = self
            .cache
            .controls
            .read()
            .values()
            .filter(|control| control.state.stops_units())
            .cloned()
            .collect();
        for control in stopped {
            let _ = self
                .env
                .stop_account_background_commands(
                    control.account_id.clone(),
                    control.reason.clone(),
                )
                .await;
            let _ = self
                .env
                .stop_account_workflows(control.account_id.clone(), control.reason.clone())
                .await;
            let Ok(machines) = self.account_machines(&control.account_id).await else {
                continue;
            };
            let fenced: HashSet<String> = self
                .cache
                .account_fences(&control.account_id)
                .into_iter()
                .map(|fence| fence.machine_id)
                .collect();
            let missing: Vec<String> = machines
                .into_iter()
                .filter(|machine| !fenced.contains(machine))
                .collect();
            if missing.is_empty() {
                continue;
            }
            let _write = self.cache.writes.lock().await;
            match self
                .store
                .add_missing_stop_fences(&control.account_id, &missing, control.revision, now_ms())
                .await
            {
                Ok(0) => {}
                Ok(_) => {
                    tracing::warn!(
                        account = %control.account_id,
                        machines = ?missing,
                        "stop fence added for a Machine that gained a stopped account"
                    );
                    let _ = self.refresh().await;
                }
                Err(error) => tracing::warn!(%error, "adding a missing stop fence failed"),
            }
        }
    }

    /// Deliver every pending fence whose Machine is connected, one command
    /// per operation at a time, and replay active confirmed `Stop` fences once
    /// per Machine connection epoch so direct-mode cutovers and restarts never
    /// lose a confirmed stop.
    pub fn run_fences(&self) {
        let all_fences = self.cache.fences.read().clone();
        for fence in all_fences.iter().filter(|f| f.state == FenceState::Pending) {
            if !self.env.machine_connected(&fence.machine_id)
                || !self.cache.fencing.lock().insert(fence.operation_id.clone())
            {
                continue;
            }
            let controls = self.clone();
            let fence = fence.clone();
            tokio::spawn(async move {
                controls.deliver(&fence).await;
                controls.cache.fencing.lock().remove(&fence.operation_id);
                let _ = controls.refresh().await;
            });
        }
        for fence in all_fences
            .into_iter()
            .filter(|f| f.state == FenceState::Confirmed && f.action == AccountFenceAction::Stop)
        {
            let still_stopped = self
                .cache
                .control(&fence.account_id)
                .is_some_and(|control| control.state.stops_units());
            if !still_stopped {
                continue;
            }
            let Some(conn_epoch) = self.env.machine_connection_epoch(&fence.machine_id) else {
                continue;
            };
            let key = (
                fence.machine_id.clone(),
                conn_epoch,
                fence.operation_id.clone(),
            );
            if self.cache.replayed_stop_fences.lock().contains(&key)
                || !self.cache.fencing.lock().insert(fence.operation_id.clone())
            {
                continue;
            }
            let controls = self.clone();
            tokio::spawn(async move {
                controls.replay_confirmed_stop(&fence, conn_epoch).await;
                controls.cache.fencing.lock().remove(&fence.operation_id);
            });
        }
    }

    /// Connection epoch on which `machine` has confirmed an active `Stop`
    /// fence for `account` (via fresh delivery or reconnect replay), or `None`
    /// when Stop has not been confirmed on the current connection (R3-H9).
    pub(super) fn confirmed_stop_conn_epoch(&self, account: &str, machine: &str) -> Option<u64> {
        let conn_epoch = self.env.machine_connection_epoch(machine)?;
        let replayed = self.cache.replayed_stop_fences.lock();
        self.cache
            .account_fences(account)
            .iter()
            .any(|fence| {
                fence.machine_id == machine
                    && fence.action == AccountFenceAction::Stop
                    && fence.state == FenceState::Confirmed
                    && replayed.contains(&(
                        fence.machine_id.clone(),
                        conn_epoch,
                        fence.operation_id.clone(),
                    ))
            })
            .then_some(conn_epoch)
    }

    /// Re-send an already-confirmed `Stop` fence once per Machine connection
    /// epoch without mutating durable Controller state.
    async fn replay_confirmed_stop(&self, fence: &Fence, conn_epoch: u64) {
        let Ok(account_id) = fence.account_id.parse::<ProviderAccountId>() else {
            return;
        };
        let Some((revision, provider_id)) =
            self.cache.control(&fence.account_id).and_then(|control| {
                Some((
                    policy::fence_revision(fence, control.revision)?,
                    control.provider_id,
                ))
            })
        else {
            return;
        };
        let request = AccountFenceRequest {
            operation_id: fence.operation_id.clone(),
            provider_id,
            account_id,
            action: AccountFenceAction::Stop,
            revision: Some(revision),
        };
        match self.env.fence(fence.machine_id.clone(), request).await {
            Ok(_) => {
                {
                    let mut replayed = self.cache.replayed_stop_fences.lock();
                    replayed.retain(|(m, epoch, _)| m != &fence.machine_id || *epoch == conn_epoch);
                    replayed.insert((
                        fence.machine_id.clone(),
                        conn_epoch,
                        fence.operation_id.clone(),
                    ));
                }
                self.run_logouts();
            }
            Err(detail) => {
                tracing::warn!(
                    account = %fence.account_id,
                    machine = %fence.machine_id,
                    detail,
                    "replaying confirmed stop fence failed; will retry"
                );
            }
        }
    }

    pub async fn deliver(&self, fence: &Fence) {
        let conn_epoch = self.env.machine_connection_epoch(&fence.machine_id);
        let Ok(account_id) = fence.account_id.parse::<ProviderAccountId>() else {
            return;
        };
        // The daemon orders fences by the control revision that wrote them
        // and refuses an older one (`conflict`): a delayed admit can never
        // undo a newer confirmed stop. A fence whose originating revision
        // cannot be established is never sent unordered; it stays pending
        // and is retried.
        let Some((revision, provider_id)) =
            self.cache.control(&fence.account_id).and_then(|control| {
                Some((
                    policy::fence_revision(fence, control.revision)?,
                    control.provider_id,
                ))
            })
        else {
            tracing::warn!(
                account = %fence.account_id,
                machine = %fence.machine_id,
                "account fence revision unknown; retrying"
            );
            let _ = self
                .store
                .record_account_fence(fence, false, "fence revision unknown", now_ms())
                .await;
            return;
        };
        let request = AccountFenceRequest {
            operation_id: fence.operation_id.clone(),
            provider_id,
            account_id,
            action: fence.action,
            revision: Some(revision),
        };
        let result = self.env.fence(fence.machine_id.clone(), request).await;
        // A refusal, including the daemon's `conflict` for a superseded
        // operation, never confirms the fence; the newer fence replaces it.
        let (confirmed, detail) = match &result {
            Ok(observation) => (
                true,
                format!("stopped {} unit(s)", observation.stopped.len()),
            ),
            Err(detail) => (false, detail.clone()),
        };
        if confirmed
            && fence.action == AccountFenceAction::Stop
            && let Some(epoch) = conn_epoch
        {
            let mut replayed = self.cache.replayed_stop_fences.lock();
            replayed.retain(|(m, e, _)| m != &fence.machine_id || *e == epoch);
            replayed.insert((fence.machine_id.clone(), epoch, fence.operation_id.clone()));
        }
        match self
            .store
            .record_account_fence(fence, confirmed, &detail, now_ms())
            .await
        {
            Ok(_) if confirmed => tracing::info!(
                account = %fence.account_id,
                machine = %fence.machine_id,
                action = ?fence.action,
                "account fence confirmed"
            ),
            Ok(_) => tracing::warn!(
                account = %fence.account_id,
                machine = %fence.machine_id,
                detail,
                "account fence unconfirmed; retrying"
            ),
            Err(error) => tracing::warn!(%error, "recording an account fence failed"),
        }
    }
}
