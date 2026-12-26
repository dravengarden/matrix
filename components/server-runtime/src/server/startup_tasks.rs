//! Self-contained Controller startup steps that `serve` sequences: the
//! Catalog preflight, local telemetry sinks, persisted timer restoration and
//! the long-running scheduler, reconciliation and dispatcher tasks.

use super::{
    provider_accounts::controls::Starts,
    stop_deadline::{StopDeadline, TASKS},
    *,
};

pub(super) mod absent_workers;
pub(super) mod lost_handoffs;
mod reconnects;
mod stored_status;

/// `--check-plugin-catalog`: report the Catalog releases this Controller can
/// read without activating any host.
pub fn print_plugin_catalog_preflight(args: &ServeArgs) -> anyhow::Result<()> {
    let catalog = crate::plugin_catalog::PluginCatalog::inspect(
        &args.data_dir,
        args.plugin_catalog_dir.clone(),
    )?;
    let released = catalog
        .entries()
        .into_iter()
        .filter(|entry| {
            matches!(
                entry.release_state,
                crate::plugin_catalog::PluginReleaseState::Ready
            )
        })
        .map(|entry| {
            serde_json::json!({
                "plugin_id": entry.plugin_id,
                "plugin_version": entry.plugin_version,
                "artifact_digest": entry.artifact_digest,
            })
        })
        .collect::<Vec<_>>();
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "schema": "dravengarden.cowboy.catalog-reader-preflight/v1",
            "status": "readable",
            "supported_release_schema": cowboy_plugin_sdk::RELEASE_SCHEMA_VERSION,
            "supported_provider_sdk_version": cowboy_provider_sdk::PROVIDER_SDK_VERSION,
            "releases": released,
            "not_checked": ["runtime_artifact_bytes", "host_activation", "database_migrations", "real_login"],
        }))?
    );
    Ok(())
}

/// Records the allocator and async runtime configuration this process uses.
pub fn log_runtime_configuration() {
    tracing::info!(
        compiled =
            crate::memory_observability::compiled_malloc_conf().unwrap_or("jemalloc defaults"),
        runtime_override = crate::memory_observability::runtime_malloc_conf_override()
            .as_deref()
            .unwrap_or("none"),
        "jemalloc configuration"
    );
    tracing::info!(
        tokio_workers = crate::config::compat::tokio_workers()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(4),
        "controller tokio runtime"
    );
}

/// Reset credits belong to provider accounts, not sessions. Restore one
/// shared timer per provider and keep them independent from session queues.
pub async fn restore_provider_reset_schedules(
    usage: &UsageService,
    store: Option<&Store>,
) -> anyhow::Result<()> {
    let Some(store) = store else {
        return Ok(());
    };
    // A restored Store can have a schedule again that was already sent. Without
    // this check no timer runs, see `start_provider_reset_timer`.
    let withdrawn = store.withdraw_resets_after_restore(now_ms()).await;
    if !withdrawn.is_empty() {
        tracing::warn!(lanes = ?withdrawn, "withdrew scheduled resets after a restore");
    }
    // A retired card's pending Service reset would fire again after a
    // rollback, spending a credit of whatever credential is active then.
    // Matched by the retired lanes, also when their Plugin binding is absent.
    let live = usage.reset_provider_ids();
    let mut lanes: Vec<String> = usage.retired_reset_provider_ids();
    lanes.extend(
        crate::store::provider_accounts::legacy_cards::RETIRED_RESET_LANES
            .iter()
            .map(|lane| (*lane).to_owned()),
    );
    lanes.sort();
    lanes.dedup();
    lanes.retain(|lane| !live.contains(lane));
    // Startup admission: a schedule a rollback could fire must be gone,
    // with its audit, before the Controller serves.
    let cancelled = store
        .cancel_retired_resets(&lanes, now_ms())
        .await
        .context("cancelling retired reset schedules")?;
    if !cancelled.is_empty() {
        tracing::info!(lanes = ?cancelled, "cancelled retired cards' scheduled resets");
    }
    for provider in &usage.reset_provider_ids() {
        match store.load_provider_reset(provider).await {
            Ok(Some(action)) => {
                usage
                    .set_reset_schedule(
                        provider.as_str(),
                        Some(crate::usage::ResetSchedule {
                            fire_at_ms: action.fire_at_ms,
                        }),
                    )
                    .await;
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, %provider, "loading scheduled provider reset"),
        }
    }
    Ok(())
}

/// Start the timer of the Service logins' resets, or none if this process could
/// not check the schedules for a restore.
pub fn start_provider_reset_timer(
    usage: &UsageService,
    store: Option<&Store>,
    shutdown: &watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    if store.is_some_and(|store| !store.reset_timers_may_run()) {
        return tokio::spawn(async {});
    }
    spawn_provider_reset_timer(usage.clone(), store.cloned(), shutdown.clone())
}

/// The same for the named accounts' resets.
pub async fn run_account_resets(state: Arc<AccountsState>) {
    let store = state.store.as_ref();
    if store.is_some_and(Store::reset_timers_may_run) {
        provider_accounts::usage::reset::schedule::run(state).await;
    }
}

/// Opens the configured local telemetry backends.
pub fn local_evidence_sinks(
    args: &ServeArgs,
    log_directory: PathBuf,
) -> anyhow::Result<Vec<Box<dyn crate::logs::EvidenceSink>>> {
    let mut local_sinks: Vec<Box<dyn crate::logs::EvidenceSink>> = Vec::new();
    if matches!(
        args.telemetry_local_backend,
        crate::logs::LocalBackend::Sqlite | crate::logs::LocalBackend::Both
    ) {
        local_sinks.push(Box::new(crate::logs::SqliteStore::open(
            log_directory,
            false,
        )?));
    }
    if matches!(
        args.telemetry_local_backend,
        crate::logs::LocalBackend::Jsonl | crate::logs::LocalBackend::Both
    ) {
        local_sinks.push(Box::new(
            crate::telemetry_file::TelemetryFile::open(
                args.telemetry_dir
                    .clone()
                    .unwrap_or_else(|| crate::telemetry_file::default_directory(&args.data_dir)),
                args.telemetry_segment_bytes,
                args.telemetry_retained_files,
                chrono::Utc::now().timestamp_millis(),
            )
            .context("opening local telemetry")?
            .with_retention_seconds(args.telemetry_retain_seconds)?,
        ));
    }
    Ok(local_sinks)
}

/// Honor agent `ScheduleWakeup`s: fires a wake-prompt (via the same dispatch
/// path) at the scheduled time. Without this, an ACP-driven agent's scheduled
/// self-checks never fire and get consumed by the next user turn instead.
pub async fn start_scheduler(
    hub: &Hub,
    store: Option<&Store>,
    runtime_health: &Arc<RuntimeHealth>,
) -> tokio::task::JoinHandle<()> {
    let (sched_tx, sched_rx) = mpsc::channel::<crate::scheduler::ScheduleCmd>(1_024);
    hub.set_scheduler_tx(sched_tx);
    runtime_health.set_scheduler(true);
    let scheduler_health = Arc::clone(runtime_health);
    let scheduler_hub = hub.clone();
    let scheduler_task = tokio::spawn(async move {
        crate::scheduler::run_scheduler(scheduler_hub, sched_rx).await;
        scheduler_health.set_scheduler(false);
        tracing::error!("scheduler exited unexpectedly");
    });
    if let Some(store) = store
        && !super::delivery_checks::timers_may_start(store).await
    {
        return scheduler_task;
    }
    // Re-arm wakeups that were pending across this restart; those already
    // overdue fire one at a time per account (catch-up for the downtime).
    if let Some(store) = store {
        match store.load_wakeups().await {
            Ok(ws) => {
                let n = ws.len();
                for (sid, fire_at_ms, prompt) in ws {
                    if hub.is_left_out(&sid) {
                        continue;
                    }
                    hub.rearm_wakeup(&sid, fire_at_ms, prompt);
                }
                if n > 0 {
                    tracing::info!(rearmed = n, "re-armed persisted scheduled wakeups");
                }
            }
            Err(e) => tracing::warn!(error = %e, "loading scheduled wakeups (skipping re-arm)"),
        }
    }
    // Re-arm user-scheduled DRAFTS across the restart. These persist inside the
    // restored sessions' drafts jsonb (not a separate table), so re-arm scans the
    // now-restored in-memory sessions. Overdue ones share the wakeups' spacing.
    hub.rearm_scheduled_drafts();
    scheduler_task
}

/// A restored Busy turn on a Machine that has not reconnected stays pending
/// rather than being judged on the Controller's grace: a Machine replaced at
/// the same time can take minutes to finish its hello (2026-11-17: OVH
/// connected 104 s after a Controller restart and its 8 surviving turns were
/// reported cut off). A Machine still absent after this bound is gone.
pub(super) const RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT: std::time::Duration =
    std::time::Duration::from_secs(10 * 60);

/// Machine WebSockets can only reconnect after Axum starts listening. Keep
/// this timer independent of the request task: real worker snapshots remove
/// their sessions from the reconciliation set, while the remainder become
/// genuine interruptions once their own Machine has been connected for a
/// bounded snapshot-settlement window. A session whose Machine has not
/// reconnected yet is not judged on the Controller's grace (see
/// [`RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT`]). In-process `local`
/// sessions have no Machine to wait for. Interrupted turns stay stopped
/// until the user submits work.
pub fn spawn_runtime_reconciliation(
    hub: &Hub,
    store: Option<&Store>,
    machine_control: &Arc<MachineControl>,
    router: &Arc<crate::runtime_router::RuntimeRouter>,
    shutdown: &watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    // A turn whose history cannot be read is judged after that is back.
    super::startup_restore::spawn_history_recovery(hub, store, shutdown);
    let grace = RUNTIME_RECONCILIATION_GRACE;
    keep_reconciling(hub, store, machine_control, router, shutdown, grace)
}

/// Judge what the last process left, and then what each worker that ends in this
/// one leaves behind.
pub(super) fn keep_reconciling(
    hub: &Hub,
    store: Option<&Store>,
    machine_control: &Arc<MachineControl>,
    router: &Arc<crate::runtime_router::RuntimeRouter>,
    shutdown: &watch::Receiver<bool>,
    grace: std::time::Duration,
) -> tokio::task::JoinHandle<()> {
    let store = store.cloned();
    let (hub, machine_control, router, mut shutdown) = (
        hub.clone(),
        Arc::clone(machine_control),
        Arc::clone(router),
        shutdown.clone(),
    );
    let absent = {
        let (hub, control, router) = (hub.clone(), machine_control.clone(), router.clone());
        let mut shutdown = shutdown.clone();
        async move {
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => {}
                () = end_absent_turns(&hub, &control, &router) => {}
            }
        }
    };
    tokio::spawn(absent);
    let looks = {
        let (hub, store, shutdown) = (hub.clone(), store.clone(), shutdown.clone());
        let (control, router) = (Arc::clone(&machine_control), Arc::clone(&router));
        look_at_connections(hub, store, control, router, shutdown)
    };
    tokio::spawn(looks);
    tokio::spawn(async move {
        let mut wait = grace;
        loop {
            let judged = reconcile_runtimes(
                &hub,
                store.as_ref(),
                &machine_control,
                &router,
                &shutdown,
                wait,
            );
            if let Err(error) = judged.await {
                tracing::error!(%error, "runtime reconciliation failed");
            }
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|stop| *stop) => return,
                () = hub.handoff_left() => wait = MACHINE_RECONNECT_SWEEP_INTERVAL,
            }
        }
    })
}

/// End the turns that no worker has any more, also long after the start.
async fn end_absent_turns(
    hub: &Hub,
    machine_control: &MachineControl,
    router: &crate::runtime_router::RuntimeRouter,
) {
    let mut workers = absent_workers::AbsentWorkers::after(absent_workers::ABSENCE_LIMIT);
    loop {
        tokio::time::sleep(MACHINE_RECONNECT_SWEEP_INTERVAL).await;
        for session in workers.look(hub, router, |machine| {
            machine_control.connection_age(machine)
        }) {
            tracing::warn!(session, "a running turn ended without its worker");
        }
    }
}

/// Ask after each new connection of a Machine what became of what was sent to it, also
/// long after the start.
async fn look_at_connections(
    hub: Hub,
    store: Option<Store>,
    machine_control: Arc<MachineControl>,
    router: Arc<crate::runtime_router::RuntimeRouter>,
    mut shutdown: watch::Receiver<bool>,
) {
    if !notices_ready(store.as_ref(), &mut shutdown).await {
        return;
    }
    let settled =
        |machine: &str| runtime_machine_settled(&machine_control, &router, machine, false);
    let owner = |session: &crate::core::SessionMeta| {
        if router.connected(&session.machine_id) {
            lost_handoffs::owner(&router, &settled, session)
        } else {
            crate::core::HandoffOwner::Unknown
        }
    };
    let look = async {
        let mut machines = reconnects::Reconnects::default();
        loop {
            for (machine, runtime) in machines.due(&router) {
                let store = store.as_ref();
                let again =
                    super::delivery_checks::after_reconnect(&hub, store, &runtime, &machine, owner);
                machines.looked(&machine, again.await);
            }
            tokio::select! {
                () = tokio::time::sleep(MACHINE_RECONNECT_SWEEP_INTERVAL) => {}
                () = super::delivery_checks::something_left(&hub) => machines.look_again(),
            }
        }
    };
    tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => {}
        () = look => {}
    }
}

/// [`spawn_runtime_reconciliation`] with the time that workers have to come back.
pub(super) fn reconcile_runtimes(
    hub: &Hub,
    store: Option<&Store>,
    machine_control: &Arc<MachineControl>,
    router: &Arc<crate::runtime_router::RuntimeRouter>,
    shutdown: &watch::Receiver<bool>,
    grace: std::time::Duration,
) -> tokio::task::JoinHandle<()> {
    let store = store.cloned();
    let (hub, machine_control, router, mut shutdown) = (
        hub.clone(),
        Arc::clone(machine_control),
        Arc::clone(router),
        shutdown.clone(),
    );
    let started = tokio::time::Instant::now();
    tokio::spawn(async move {
        if !notices_ready(store.as_ref(), &mut shutdown).await {
            return;
        }
        let mut wait = grace.saturating_sub(started.elapsed());
        let mut handoffs = lost_handoffs::LostHandoffs::default();
        let mut statuses = stored_status::StoredStatuses::default();
        loop {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        tracing::info!("runtime reconciliation cancelled by shutdown");
                        return;
                    }
                    continue;
                }
            }
            let absence_expired = started.elapsed() >= RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT;
            let interrupted = hub.finalize_settled_runtime_reconciliation(|machine_id| {
                runtime_machine_settled(&machine_control, &router, machine_id, absence_expired)
            });
            if !interrupted.is_empty() {
                tracing::warn!(
                    count = interrupted.len(),
                    elapsed_seconds = started.elapsed().as_secs(),
                    "runtime reconciliation settled without detached owners"
                );
            }
            let settled = |machine_id: &str| {
                runtime_machine_settled(&machine_control, &router, machine_id, absence_expired)
            };
            let next = handoffs
                .settle(&hub, store.as_ref(), &router, settled)
                .await;
            // A notice waits for its Machine, however long that is away.
            let owner = |session: &crate::core::SessionMeta| {
                if router.connected(&session.machine_id) {
                    lost_handoffs::owner(&router, &settled, session)
                } else {
                    crate::core::HandoffOwner::Unknown
                }
            };
            let checked = super::delivery_checks::after_replay(&hub, store.as_ref(), owner).await;
            let waits = statuses.settle(&hub, store.as_ref(), settled).await || !checked;
            wait = if hub.runtime_reconciliation_pending() || waits {
                MACHINE_RECONNECT_SWEEP_INTERVAL
            } else if let Some(next) = next {
                next
            } else {
                return;
            };
        }
    })
}

/// The end of a turn settles notices, so it is judged only after a Home that opens
/// slowly has them. `false` on shutdown.
async fn notices_ready(store: Option<&Store>, shutdown: &mut watch::Receiver<bool>) -> bool {
    let Some(store) = store else {
        return true;
    };
    tokio::select! {
        () = store.notices_ready() => true,
        _ = shutdown.wait_for(|stop| *stop) => false,
    }
}

/// Whether the interruption that a restart is blamed for may still be withdrawn:
/// a Machine that has just connected reports its idle worker before it repeats
/// the events of that worker, and the end of the turn can be among them.
pub(super) fn cut_off_may_be_withdrawn(state: &AppState, session: &str) -> bool {
    let window = std::time::Duration::from_secs(RUNTIME_SNAPSHOT_SETTLEMENT_SECONDS);
    state.hub.is_reported_cut_off(session)
        && state
            .hub
            .session_info(session)
            .and_then(|info| state.machine_control.connection_age(&info.meta.machine_id))
            .is_some_and(|age| age < window)
}

pub(super) fn runtime_machine_settled(
    machine_control: &MachineControl,
    router: &crate::runtime_router::RuntimeRouter,
    machine_id: &str,
    absence_expired: bool,
) -> bool {
    // The absence cap is for a Machine that never came back; one that did
    // still gets its whole snapshot-settlement window.
    machine_id == "local"
        || machine_control
            .connection_age(machine_id)
            .map_or(absence_expired, |age| {
                age >= std::time::Duration::from_secs(RUNTIME_SNAPSHOT_SETTLEMENT_SECONDS)
                    && router
                        .runtime(machine_id)
                        .is_some_and(|runtime| runtime.inventory_settled())
            })
}

/// The same in the running Controller, which started this long ago.
pub(super) fn controller_machine_settled(
    state: &AppState,
    machine_id: &str,
    since: std::time::Duration,
) -> bool {
    let absence_expired = since >= RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT;
    let (control, router) = (&state.machine_control, &state.runtime_router);
    runtime_machine_settled(control, router, machine_id, absence_expired)
}

/// Starts notification delivery with the Controller's shutdown signal.
pub fn spawn_notifications(state: &Arc<AppState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(notifications::run(
        Arc::clone(state),
        state.shutdown.clone(),
    ))
}

/// The signal to stop with its deadline, and the record of this start.
#[must_use]
pub fn begin_starts(
    data_dir: &std::path::Path,
) -> (
    watch::Sender<bool>,
    watch::Receiver<bool>,
    StopDeadline,
    Arc<Starts>,
) {
    // Before the record: from then on a stop has to be told from a crash.
    let asked = super::stop_signal();
    let starts = Starts::begin(data_dir);
    tokio::spawn(stop_before_serving(asked, Arc::clone(&starts)));
    let (signal, shutdown, stop) = super::stop_deadline::channel();
    (signal, shutdown, stop, starts)
}

/// A stop during the start still ends the process at once, as it does without
/// a handler. It is only recorded first, so that it does not look like a crash.
async fn stop_before_serving(asked: impl Future<Output = ()>, starts: Arc<Starts>) {
    tokio::select! {
        biased;
        () = asked => {}
        () = starts.serving() => return,
    }
    starts.stopping();
    tracing::info!("asked to stop before the start was over");
    std::process::exit(0);
}

/// Starts the prompt dispatcher that drains the Hub's ready queue into
/// agents, and records its liveness in runtime health. Nothing may start a
/// session before it: this is where a crash loop is told.
pub fn spawn_dispatcher(
    state: &Arc<AppState>,
    dispatch_rx: mpsc::Receiver<DispatchReq>,
    starts: &Starts,
) -> tokio::task::JoinHandle<()> {
    starts.apply(&state.accounts);
    super::mcp_bindings::launch::start(state);
    // Account controls settle reservations and fences the dispatcher relies on.
    super::provider_accounts::controls::start(&state.accounts);
    // Resends every unacknowledged credential generation (wipes included).
    super::provider_auth_flow::reconciler::start(state);
    state.runtime_health.set_dispatcher(true);
    let dispatcher_health = Arc::clone(&state.runtime_health);
    let dispatcher_state = Arc::clone(state);
    let dispatcher_shutdown = state.shutdown.clone();
    let dispatcher_exit_state = dispatcher_shutdown.clone();
    tokio::spawn(async move {
        run_dispatcher(dispatcher_state, dispatch_rx, dispatcher_shutdown).await;
        dispatcher_health.set_dispatcher(false);
        if *dispatcher_exit_state.borrow() {
            tracing::info!("dispatcher stopped after shutdown");
        } else {
            tracing::error!("dispatcher exited while Matrix was still serving");
        }
    })
}

/// The background tasks `serve` drains after Axum stops and the Catalog
/// observer has shut down. Persistence closes last: the dispatcher returns
/// undelivered prompts first, telemetry drains, then the write-behind store
/// flushes in the time that [`StopDeadline`] keeps for it.
pub struct ControllerTasks {
    pub hub: Hub,
    pub scheduler_task: tokio::task::JoinHandle<()>,
    pub automations_task: tokio::task::JoinHandle<()>,
    pub reset_task: tokio::task::JoinHandle<()>,
    pub runtime_reconciliation_task: tokio::task::JoinHandle<()>,
    pub web_push_task: tokio::task::JoinHandle<()>,
    pub dispatcher_task: tokio::task::JoinHandle<()>,
    pub machine_presence_task: Option<tokio::task::JoinHandle<()>>,
    pub telemetry_shutdown: Observability,
}

impl ControllerTasks {
    /// Stop within [`TASKS`], so that the store writer keeps its
    /// share. A dispatch that is cut leaves what a crash leaves: a prompt that
    /// the Machine's connection has is uncertain and is never sent again by
    /// itself, and any other is still in the stored queue.
    pub async fn shutdown(self, stop: &StopDeadline) {
        let Self {
            hub,
            scheduler_task,
            automations_task,
            reset_task,
            runtime_reconciliation_task,
            web_push_task,
            mut dispatcher_task,
            machine_presence_task,
            telemetry_shutdown,
        } = self;
        scheduler_task.abort();
        automations_task.abort();
        reset_task.abort();
        runtime_reconciliation_task.abort();
        web_push_task.abort();
        match stop.within(TASKS, "dispatcher", &mut dispatcher_task).await {
            Some(Ok(())) => {}
            Some(Err(error)) => tracing::error!(%error, "dispatcher task failed during shutdown"),
            // Its dispatches end with it, before the writer takes its last write.
            None => dispatcher_task.abort(),
        }
        // Finding 6 / Round 2 #12: drain runtime-teardown notice requeues
        // before closing persistence. A cut one leaves what a crash leaves.
        let requeues = hub.drain_teardown_requeues(std::time::Duration::from_secs(5));
        stop.within(TASKS, "teardown requeues", requeues).await;
        if let Some(task) = machine_presence_task {
            task.abort();
        }
        stop.within(TASKS, "telemetry", telemetry_shutdown.drain())
            .await;
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::file_origin::DataFile;

    #[tokio::test]
    async fn a_start_after_a_restore_has_no_scheduled_reset_for_a_timer() {
        let fixture = peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        // Not observed, no restore, restored.
        for (origin, left, timers) in [
            (None, 1, false),
            (Some(None), 1, true),
            (Some(Some(5)), 0, true),
        ] {
            if let Some(last_restore) = origin {
                store.origins().suppose(DataFile::Main, last_restore);
            }
            let set = store.upsert_account_reset_schedule("owner", "acct", 1, "key", "sign-in");
            set.await.unwrap();
            restore_provider_reset_schedules(&state.usage, Some(store))
                .await
                .unwrap();
            let due = store.due_account_reset_schedules(now_ms(), 9).await;
            assert_eq!(due.unwrap().len(), left);
            assert_eq!(store.reset_timers_may_run(), timers);
            // Without the check, both timers end at once instead of running.
            let (_stop, stopped) = watch::channel(false);
            let mut service = start_provider_reset_timer(&state.usage, Some(store), &stopped);
            let mut named = tokio::spawn(run_account_resets(Arc::clone(&state.accounts)));
            let short = std::time::Duration::from_secs(1);
            let ended = tokio::time::timeout(short, &mut service).await.is_ok();
            assert_eq!(ended, !timers);
            let ended = tokio::time::timeout(short, &mut named).await.is_ok();
            assert_eq!(ended, !timers);
            service.abort();
            named.abort();
        }
    }
}
