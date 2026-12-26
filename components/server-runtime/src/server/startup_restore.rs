//! Index and live-tail restore of the Hub from durable state at Controller startup.

use super::*;
mod history_recovery;
mod ledger;
pub(super) use history_recovery::{spawn_history_recovery, still_broken};
pub use ledger::{home_directory, locate_domains};
#[cfg(test)]
pub(super) use ledger::{locate_moved, locate_records};
mod residency;
#[cfg(debug_assertions)]
pub(super) mod without_main;

/// Rehearse only the read side of a Controller start. Never enters serving mode.
///
/// # Errors
/// Refuses release builds, missing evidence and incomplete restoration.
pub fn check_start_without_main(args: &ServeArgs) -> anyhow::Result<()> {
    anyhow::ensure!(args.check_start_without_main, "ledger rehearsal is off");
    #[cfg(debug_assertions)]
    {
        let restored = without_main::restore(args)?;
        println!("ledger rehearsal restored {} sessions", restored.len());
        Ok(())
    }
    #[cfg(not(debug_assertions))]
    anyhow::bail!("ledger rehearsal is unavailable in a release")
}

/// Warm the Hub from durable state before any client connects: settings,
/// Draft directories, workspace orders, session folders, all metadata and
/// live session tails, transcript anchors and subagent marks, continuations,
/// forks and artifacts. Persisted Busy turns stay guarded until their Machine
/// runtime has had one bounded reconnect window.
pub async fn restore_hub_from_store(store: &Store, hub: &Hub) -> anyhow::Result<()> {
    #[cfg(test)]
    store.hub_restore_begins();
    let started = std::time::Instant::now();
    let mut phase = started;
    let mut timings = Vec::new();
    macro_rules! lap {
        ($name:literal) => {{
            let now = std::time::Instant::now();
            timings.push(($name, now.duration_since(phase).as_millis()));
            super::startup_phases::done($name);
            phase = now;
        }};
    }
    // Before the marks and what belongs to them are read.
    if let Err(error) = store.check_trash_marks().await {
        // Sessions of a move show as in the Trash and take no work.
        let error = format!("{error:#}");
        tracing::error!(%error, "nothing in the Trash is deleted until the next start");
        hub.refuse_trash_deletion(error.into());
    }
    let settings = store
        .load_settings()
        .await
        .context("loading persisted auth settings")?;
    hub.load_settings(settings);
    let lost = store.library_lost().await;
    if lost.is_none() {
        store
            .integrate_draft_folders()
            .await
            .context("integrating Draft directories")?;
    }
    hub.restore_workspace_orders(store.load_workspace_orders().await?);
    if let Some(reason) = store.orders_lost().await {
        hub.lose_orders(reason);
    }
    if let Some(reason) = lost {
        hub.lose_folders(reason);
    } else {
        let folders = store
            .load_session_folders()
            .await
            .context("loading session folders")?;
        hub.restore_session_folders(folders);
    }
    // Restore the identity index before admitting any client or Machine.
    hub.remember_session_ids(
        store
            .retained_session_ids()
            .await
            .context("loading retained session identities")?,
    );
    // Before anything reads or changes a session.
    let mut left_out = residency::left_out_sessions(store).await?;
    if let Some(reason) = store.every_session_held() {
        hub.hold_every_session(reason);
    }
    for (id, _) in store.pending_agent_advances().await? {
        if !hub.is_left_out(&id) {
            left_out.entry(id).or_insert_with(|| {
                crate::store::session_marks::LeftOut::Unavailable(
                    "unfinished session agent advance requires operator recovery".to_owned(),
                )
            });
        }
    }
    residency::await_actors(store, hub, &mut left_out);
    lap!("settings");
    let (mut restored, cold_projections) =
        residency::load_restored_sessions(store, hub, left_out).await?;
    lap!("index_and_live_tails");
    let cold_count = cold_projections.len();
    managed_calls::prune_settled_restored_notices(store, &mut restored).await;
    withdraw_restored_peer_reminders(store, &mut restored).await;
    lap!("queue_repair");
    let restored_count = restored.len();
    // Load required lineage edges with retry before admitting requests or event
    // writes (fail-closed on persistent failure).
    let lineage_edges = load_required_lineage_edges(store).await?;
    hub.warm_lineage_edges(&lineage_edges);
    lap!("lineage");
    match store
        .recent_transcript_anchors(crate::transcript_anchors::HUB_WARM_ANCHORS)
        .await
    {
        Ok(anchors) => hub.warm_transcript_anchors(anchors),
        Err(error) => tracing::warn!(%error, "warming transcript anchors failed"),
    }
    lap!("anchors");
    match store
        .recent_subagent_snapshots(crate::transcript_anchors::WARM_SNAPSHOT_MARKS)
        .await
    {
        Ok(mut snapshots) => {
            snapshots.retain(|(session, _)| !hub.is_absent(session));
            hub.warm_subagent_marks(snapshots);
        }
        Err(error) => tracing::warn!(%error, "warming subagent marks failed"),
    }
    lap!("subagent_marks");
    // Detached workers outlive this control-plane process. Keep
    // persisted Busy turns guarded until their Machine runtime has had
    // one bounded reconnect window to prove ownership; only then may a
    // missing worker become Interrupted.
    hub.set_residency_store(store.clone());
    hub.restore_reconciling_runtime_with_cold_tails(restored, &cold_projections);
    ledger::keep_moved_output(store, hub).await?;
    super::library::transfers::hold_open(store, hub).await?;
    lap!("hub_restore");
    let dispatches = store
        .recent_prompt_dispatches(crate::store::prompt_dispatches::STARTUP_HYDRATE_PER_SESSION)
        .await
        .context("loading recent prompt dispatches")?;
    hub.hydrate_prompt_dispatches(dispatches);
    lap!("prompt_dispatches");
    crate::session_context::restore_announcements(hub);
    hub.restore_continuations();
    hub.restore_forks();
    hub.restore_triggers();
    hub.restore_subagent_identities();
    hub.restore_swarm_identities();
    lap!("relationships");
    restore_launch_policies(store, hub).await?;
    lap!("policies");
    hub.warm_lineage_edges(&lineage_edges);
    hub.restore_sidebar_parents(&lineage_edges);
    for meta in hub.session_list() {
        if let Ok(ctx) = crate::session_context::read(hub, &meta.id) {
            for link in ctx.waiting {
                if link.before > 0 {
                    hub.freeze_lineage_prefix(&link.session_id, link.before);
                }
            }
        }
    }
    for (source_id, before_seq) in hub.staging_fork_freeze_floors() {
        hub.freeze_lineage_prefix(&source_id, before_seq);
    }
    if let Ok(reserved_floors) = store.load_reserved_duplicate_freeze_floors().await {
        for (source_id, before_seq) in reserved_floors {
            hub.freeze_lineage_prefix(&source_id, before_seq);
        }
    }
    hub.set_artifacts(store.artifacts());
    timings.push(("sidebar_and_freeze", phase.elapsed().as_millis()));
    super::startup_phases::done("sidebar_and_freeze");
    tracing::info!(restored = restored_count, resident = restored_count - cold_count, cold = cold_count, elapsed_ms = started.elapsed().as_millis(), phases_ms = ?timings, "persistence wired");
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn unfinished_legacy_advance_holds_only_its_session() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts")).await?;
    store.migrate().await?;
    for id in ["pending", "ready", "held"] {
        store
            .insert_session(&crate::store::fixtures::session(id))
            .await?;
    }
    store
        .execute_for_test(
            r#"INSERT INTO settings(key,value) VALUES
               ('session_ledger:session:held','{"state":"held","reason":"needs settlement"}')"#,
        )
        .await?;
    let Some(crate::store::session_marks::LeftOut::Unavailable(original)) =
        store.left_out_sessions().await?.remove("held")
    else {
        panic!("expected an existing hold before inserting the advance");
    };
    store
        .execute_for_test(
            "INSERT INTO session_agent_advances VALUES
             ('held','h','{}','{}','stop_requested',NULL,1,1),
             ('pending','o','{}','{}','planned',NULL,1,1),
             ('ready','p','{}','{}','aborted',NULL,1,1)",
        )
        .await?;
    let hub = Hub::new();
    let (tx, mut dispatches) = tokio::sync::mpsc::channel(4);
    hub.set_dispatch_tx(tx);
    restore_hub_from_store(&store, &hub).await?;
    assert_eq!(hub.left_out_reason("held"), Some(original));
    for id in ["pending", "held"] {
        assert!(hub.is_left_out(id));
        assert!(hub.session_info(id).is_none());
        assert_eq!(
            hub.submit(
                id,
                "test".into(),
                vec![],
                None,
                &crate::prompt_origin::RequestCaller::Person
            ),
            crate::core::PromptAdmission::Rejected
        );
    }
    assert!(matches!(
        dispatches.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    let visible = hub.session_list_for_client(|_| true);
    let held = visible.iter().find(|row| row.id == "pending").unwrap();
    assert_eq!(
        held.history_unavailable.as_deref(),
        Some("unfinished session agent advance requires operator recovery")
    );
    assert!(!hub.is_left_out("ready"));
    assert!(hub.session_info("ready").is_some());
    let mut pending = store.pending_agent_advances().await?;
    pending.sort();
    assert_eq!(
        pending,
        vec![
            ("held".to_owned(), "h".to_owned()),
            ("pending".to_owned(), "o".to_owned())
        ]
    );
    Ok(())
}

async fn restore_launch_policies(store: &Store, hub: &Hub) -> anyhow::Result<()> {
    hub.restore_workflow_agent_identities();
    let workflow_agents = store
        .non_confirmed_workflow_agents()
        .await
        .context("loading durable workflow agent launch policies")?;
    let workflow_policies: Vec<(String, crate::runtime_wire::WorkflowAgentLaunchPolicy)> =
        workflow_agents
            .into_iter()
            .map(|a| {
                (
                    a.session_id,
                    crate::runtime_wire::WorkflowAgentLaunchPolicy {
                        workflow_id: a.workflow_id,
                        agent_id: a.agent_id,
                        parent_session_id: a.parent_session_id,
                        role: a.role,
                        type_name: a.type_name,
                        enable_write_tools: a.enable_write_tools,
                        enable_mcp_tools: a.enable_mcp_tools,
                        system_prompt: a.system_prompt,
                    },
                )
            })
            .collect();
    hub.reconcile_workflow_agent_identities(&workflow_policies);
    hydrate_session_experiment_overrides(store, hub).await?;
    Ok(())
}

/// A reminder's waiting condition was observed by the previous Controller.
/// Withdraw saved queue copies before the Hub can dispatch them. An unclaimed
/// reminder retires its `peer_notices` row atomically with the queue copy
/// that carried it; a claimed, accepted or echoed reminder (or one whose
/// atomic retirement did not apply) stays queued for durable reconciliation.
/// Their watch records retain the reminder history for the resumed observer.
async fn withdraw_restored_peer_reminders(store: &Store, restored: &mut [RestoredSession]) {
    for session in restored {
        let candidates: Vec<String> = session
            .queue
            .iter()
            .filter(|row| is_session_notice_candidate(row))
            .filter_map(|row| row.cmid.clone())
            .collect();
        let mut changed = false;
        for cmid in candidates {
            let ledger = match store.peer_notice(&session.meta.id, &cmid).await {
                Ok(ledger) => ledger,
                Err(error) => {
                    tracing::warn!(session = %session.meta.id, %error, "could not read peer reminder ledger during restore");
                    continue;
                }
            };
            let Some(ledger) = ledger else {
                // A pre-ledger reminder has no durable row to retire; leave
                // non-reminder session notices intact for dispatch/adoption.
                if crate::agent_model::is_peer_reminder_cmid(&cmid) {
                    session
                        .queue
                        .retain(|row| row.cmid.as_deref() != Some(cmid.as_str()));
                    changed = true;
                }
                continue;
            };
            if ledger.notice_kind != crate::store::PeerNoticeKind::Reminder {
                continue;
            }
            let mut next = session.queue.clone();
            next.retain(|row| row.cmid.as_deref() != Some(cmid.as_str()));
            let retired = store
                .withdraw_unclaimed_peer_reminder(
                    &session.meta.id,
                    &ledger.ledger.completion_id,
                    crate::store::PendingSnapshot {
                        queue: &next,
                        drafts: &session.drafts,
                    },
                    chrono::Utc::now().timestamp_millis(),
                )
                .await;
            match retired {
                Ok(true) => session.queue = next,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(session = %session.meta.id, %error, "could not retire peer reminder during restore");
                }
            }
        }
        if changed
            && let Err(error) = store
                .update_pending(&session.meta.id, &session.queue, &session.drafts)
                .await
        {
            tracing::warn!(session = %session.meta.id, %error, "could not persist withdrawn peer reminders during restore");
        }
    }
}

fn is_session_notice_candidate(row: &crate::core::QueuedMessage) -> bool {
    matches!(&row.origin, Some(crate::prompt_origin::DeliveryOrigin::Cowboy { source }) if source == "session_notice")
        && row
            .cmid
            .as_deref()
            .is_some_and(|cmid| cmid.starts_with(crate::agent_model::PEER_NOTICE_PREFIX))
}

#[cfg(test)]
fn is_peer_reminder(row: &crate::core::QueuedMessage) -> bool {
    is_session_notice_candidate(row)
        && row
            .cmid
            .as_deref()
            .is_some_and(crate::agent_model::is_peer_reminder_cmid)
}

async fn hydrate_session_experiment_overrides(store: &Store, hub: &Hub) -> anyhow::Result<()> {
    let assignments = store
        .list_active_session_experiment_assignments()
        .await
        .context("loading durable session experiment assignments")?;
    let mut by_session: std::collections::BTreeMap<
        String,
        Vec<crate::store::experiments::SessionExperimentAssignmentRecord>,
    > = std::collections::BTreeMap::new();
    for assignment in assignments {
        if hub.is_absent(&assignment.session_id) {
            continue;
        }
        by_session
            .entry(assignment.session_id.clone())
            .or_default()
            .push(assignment);
    }
    for (session_id, rows) in by_session {
        hub.apply_session_experiment_assignments(&session_id, &rows);
    }
    Ok(())
}

async fn load_required_lineage_edges(
    store: &Store,
) -> anyhow::Result<Vec<crate::store::LineageEdge>> {
    let mut last_error = None;
    for attempt in 0..3 {
        match store.load_all_lineage_edges().await {
            Ok(edges) => return Ok(edges),
            Err(err) => {
                tracing::warn!(%err, attempt = attempt + 1, "retrying required lineage edge load");
                last_error = Some(err);
                tokio::time::sleep(std::time::Duration::from_millis(100 * (1 << attempt))).await;
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| anyhow::anyhow!("required lineage edges unavailable"))
        .context("loading required lineage edges during startup recovery"))
}

/// What startup persistence produced: the Hub (warmed from the database when
/// one is configured), the store with its write-behind writer, and the
/// admission fences restored before any background writers run. The purge
/// sweeper starts separately after the listener has bound.
pub struct Persistence {
    pub hub: Hub,
    pub store: Option<Store>,
    pub health: Option<Arc<PersistenceHealth>>,
    pub session_id_floor: u64,
    pub plugin_lifecycle_fences: PluginLifecycleFences,
    pub telemetry_binding_fence: crate::telemetry_binding::LegacyFence,
    pub managed_export_activation: Option<crate::telemetry_plugin::background_policy::Activation>,
}

/// `--check-startup-admission`: whether the startup gates that depend on
/// durable session state would admit this Controller, checked read-only
/// beside the serving one (no vault or instance lock, migration, write or
/// listener). A component activator runs it for a candidate before stopping
/// anything, and for its rollback target to learn whether that one could
/// start. Prints one JSON report: `admissible` (live sessions on retired
/// default accounts of an admitted dataset are listed with `started_despite`),
/// `refused` (also the error, so the exit status fails) or `unverified` when
/// the answer cannot be established read-only (a missing database, a schema
/// older than this binary's migrations, a timeout, an unreadable Service
/// identity). With a configured Home it also opens the ledger read-only and
/// refuses one this release cannot serve (`startup_restore/ledger.rs`).
pub async fn check_startup_admission(args: &ServeArgs) -> anyhow::Result<()> {
    let identity = std::fs::symlink_metadata(args.data_dir.join("service-id"))
        .is_ok()
        .then(|| crate::service_identity::inspect(&args.data_dir));
    let settlement = admission_settlement(
        crate::provider_service::recorded_admission(&args.data_dir),
        identity,
    );
    let read = async {
        let Some(url) = args.database_url() else {
            return Ok(Vec::new());
        };
        let store = Store::connect_read_only(url, args.data_dir.join("artifacts"))
            .await
            .context("opening the database read-only")?;
        store
            .live_retired_default_sessions()
            .await
            .context("reading live sessions on retired legacy default accounts")
    };
    let report = match tokio::time::timeout(std::time::Duration::from_secs(30), read).await {
        Ok(Ok(live)) => admission_report(&settlement, live),
        Ok(Err(error)) => AdmissionReport::unverified(format!("{error:#}")),
        Err(_) => AdmissionReport::unverified("timed out after 30s".to_owned()),
    };
    let ledger = ledger::check(args);
    let ledger_refusal = ledger.as_ref().and_then(|check| check.refusal.clone());
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "schema": "dravengarden.cowboy.startup-admission-preflight/v1",
            "status": if ledger_refusal.is_some() { "refused" } else { report.status },
            "ledger": ledger.map(|check| check.report),
            "retired_default_sessions": report.sessions,
            "started_despite": report.admitted,
            "unverified": report.unverified,
            "not_checked": [
                "provider_credentials",
                "machine_wipe_acknowledgements",
                "database_migrations",
                "configuration",
            ],
        }))?
    );
    if let Some(reason) = ledger_refusal {
        anyhow::bail!("this release cannot serve the Home ledger: {reason}");
    }
    match report.status {
        "refused" => provider_accounts::retirement::refuse_live_sessions(&report.sessions),
        _ => Ok(()),
    }
}

/// What startup does with live sessions on retired default accounts
/// (`retirement::admit_store`): it starts despite them once the vault's
/// recorded admission names this Service dataset, and refuses otherwise.
enum Settlement {
    /// No recorded admission for this dataset: startup refuses them.
    Refused,
    /// Admitted for this dataset: startup logs them and starts.
    Admitted,
    /// An existing Service identity could not be read.
    Unknown(String),
}

/// `identity` is `None` when no Service identity exists yet: startup then
/// creates a new one, which no recorded admission names.
fn admission_settlement(
    admitted: Option<crate::provider_service::AdmittedRetirement>,
    identity: Option<anyhow::Result<String>>,
) -> Settlement {
    match (admitted, identity) {
        (_, Some(Err(error))) => {
            Settlement::Unknown(format!("reading the Service identity: {error:#}"))
        }
        (Some(admitted), Some(Ok(id))) if id == admitted.dataset => Settlement::Admitted,
        _ => Settlement::Refused,
    }
}

struct AdmissionReport {
    status: &'static str,
    sessions: Vec<String>,
    admitted: bool,
    unverified: Option<String>,
}

impl AdmissionReport {
    fn unverified(reason: String) -> Self {
        Self {
            status: "unverified",
            sessions: Vec::new(),
            admitted: false,
            unverified: Some(reason),
        }
    }
}

fn admission_report(settlement: &Settlement, live: Vec<String>) -> AdmissionReport {
    let report = |status, admitted| AdmissionReport {
        status,
        sessions: Vec::new(),
        admitted,
        unverified: None,
    };
    if let Settlement::Unknown(reason) = settlement {
        // Startup itself cannot read the identity either.
        return AdmissionReport {
            sessions: live,
            ..AdmissionReport::unverified(reason.clone())
        };
    }
    if live.is_empty() {
        return report("admissible", false);
    }
    match settlement {
        Settlement::Admitted => AdmissionReport {
            sessions: live,
            ..report("admissible", true)
        },
        Settlement::Refused => AdmissionReport {
            sessions: live,
            ..report("refused", false)
        },
        Settlement::Unknown(_) => unreachable!("handled above"),
    }
}

/// Phase 2: when --database-url is supplied, hook in the persistent store.
/// Migrations run on every start (sqlx tracks applied versions, so it's
/// idempotent); the in-memory Hub is then warmed from the DB before WS
/// clients can connect. Without a database URL the daemon falls back to
/// pure in-memory mode — same behaviour as before, useful for dev or for
/// running on a host without durable storage configured.
pub async fn open_persistence(
    args: &ServeArgs,
    core_security: Option<&crate::core_security::Config>,
    plugin_dir: &crate::plugin_dir::PluginDir,
    (service_id, provider_auth): (&str, &crate::provider_service::ProviderAuthService),
    managed_export_policy: Option<
        Arc<crate::telemetry_plugin::background_policy::BackgroundPolicy>,
    >,
    runtime_health: &Arc<RuntimeHealth>,
    lifetime: &mut super::persistence_lifetime::PersistenceLifetime,
) -> anyhow::Result<Persistence> {
    ledger::refuse_newer(args, lifetime.ledger_reader())?;
    if let Some(url) = args.database_url() {
        let store = Store::connect(url, args.data_dir.join("artifacts"))
            .await
            .context("connecting database")?;
        if lifetime.runs_session_actors() {
            store.runs_session_actors();
        }
        super::startup_phases::done("database");
        ledger::observe_origin(args, &store).await?;
        super::startup_phases::done("main_store_origin");
        store.migrate().await.context("running migrations")?;
        super::startup_phases::done("migrations");
        // Before anything asks for a user. If the sign-ins are lost, the start goes
        // on: health and logs can be read, and every request with one is refused.
        store
            .start_sign_ins(args.ledger_reader_floor.as_deref())
            .await
            .context("locating the sign-ins")?;
        ledger::locate_transcripts(args, &store).await?;
        ledger::settle_session_marks(args, &store).await?;
        ledger::locate_moved(args, &store).await?;
        ledger::locate_records(args, &store).await?;
        // Before retiring account rows, validate the credentials and sessions.
        // A previously admitted dataset can settle rejected intake rows here.
        provider_accounts::retirement::admit_store(provider_auth, &store, service_id)
            .await
            .context("admitting the legacy card retirement")?;
        // After both credential gates, before anything is served: never from
        // a CLI that may share a database with a Controller from before the
        // retirement.
        store
            .retire_legacy_card_rows()
            .await
            .context("removing retired legacy card rows")?;
        store
            .initialize_core_security(core_security, plugin_dir)
            .await
            .context("initializing core security authority")?;
        // Restore durable admission fences before any background writer,
        // sweeper, Plugin host or runtime can race the startup scan.
        let plugin_lifecycle_fences = plugin_uninstall::recover_fences(Some(&store), service_id)
            .await
            .context("restoring Plugin lifecycle fences")?;
        let telemetry_binding_fence =
            crate::telemetry_binding::LegacyFence::recover(Some(&store), service_id)
                .await
                .context("restoring Service telemetry binding fence")?;
        let managed_export_activation = match managed_export_policy {
            Some(policy) => Some(policy.activate(&store).await),
            None => None,
        };
        super::startup_phases::done("admission_and_fences");
        let health = Arc::new(PersistenceHealth::default());
        let (sink, rx) = StoreSink::channel(STORE_QUEUE_CAPACITY, Arc::clone(&health));
        let hub = Hub::with_store(Some(sink));
        // Nothing has read the library yet, and nothing else writes.
        Box::pin(store.move_asked_library()).await;
        super::startup_phases::done("library_move");
        restore_hub_from_store(&store, &hub).await?;
        lifetime
            .start_writer(
                store.clone(),
                rx,
                &hub,
                runtime_health.clone(),
                health.clone(),
            )
            .await?;
        let store_shutdown_rx = lifetime.store_shutdown();
        // Observed subagent transcripts have their own bounded writer, so
        // they can never delay the session timeline's persistence.
        crate::subagent_transcripts::spawn_writer(store.clone());
        super::cache_metrics_api::heartbeat::sample_calls(
            hub.clone(),
            store.clone(),
            store_shutdown_rx.clone(),
        );
        let backfill_store = store.clone();
        let backfill_shutdown = store_shutdown_rx.clone();
        tokio::spawn(async move {
            run_turn_cache_backfill(backfill_store, backfill_shutdown).await;
        });
        // Capture live cache evidence from the first dispatch. Unlike
        // retention/GC, this collector must not wait for the startup grace.
        crate::store::cache_events::run(store.clone());
        Ok(Persistence {
            hub,
            store: Some(store),
            health: Some(health),
            session_id_floor: 1, // Legacy Supervisor constructor argument.
            plugin_lifecycle_fences,
            telemetry_binding_fence,
            managed_export_activation,
        })
    } else {
        tracing::info!("no --database-url: running in-memory only");
        let plugin_lifecycle_fences = plugin_uninstall::recover_fences(None, service_id).await?;
        let telemetry_binding_fence =
            crate::telemetry_binding::LegacyFence::recover(None, service_id).await?;
        let managed_export_activation = None;
        Ok(Persistence {
            hub: Hub::new(),
            store: None,
            health: None,
            session_id_floor: 1,
            plugin_lifecycle_fences,
            telemetry_binding_fence,
            managed_export_activation,
        })
    }
}

#[cfg(test)]
mod admission_report_tests {
    use super::{Settlement, admission_report, admission_settlement};
    use crate::provider_service::AdmittedRetirement;

    fn admitted(dataset: &str) -> Option<AdmittedRetirement> {
        Some(AdmittedRetirement {
            dataset: dataset.to_owned(),
            wipes: std::collections::BTreeMap::new(),
        })
    }

    fn report(settlement: &Settlement, live: &[&str]) -> (&'static str, Vec<String>) {
        let live = live.iter().map(|id| (*id).to_owned()).collect();
        let report = admission_report(settlement, live);
        (report.status, report.sessions)
    }

    #[test]
    fn settlement_needs_a_recorded_admission_of_this_dataset() {
        let ok = || Some(anyhow::Ok("svc".to_owned()));
        let unreadable = || Some(Err(anyhow::anyhow!("symlinked")));
        assert!(matches!(
            admission_settlement(None, ok()),
            Settlement::Refused
        ));
        assert!(matches!(
            admission_settlement(admitted("other"), ok()),
            Settlement::Refused
        ));
        assert!(matches!(
            admission_settlement(admitted("svc"), ok()),
            Settlement::Admitted
        ));
        // Startup creates a new identity, which no admission names.
        assert!(matches!(
            admission_settlement(admitted("svc"), None),
            Settlement::Refused
        ));
        // Startup cannot read an existing broken identity either.
        for marker in [admitted("svc"), None] {
            assert!(matches!(
                admission_settlement(marker, unreadable()),
                Settlement::Unknown(_)
            ));
        }
    }

    #[test]
    fn live_sessions_refuse_only_without_a_recorded_admission() {
        let unknown = Settlement::Unknown("identity".to_owned());
        for settlement in [&Settlement::Refused, &Settlement::Admitted] {
            assert_eq!(report(settlement, &[]), ("admissible", vec![]));
        }
        let live = vec!["live".to_owned()];
        assert_eq!(
            report(&Settlement::Refused, &["live"]),
            ("refused", live.clone())
        );
        assert_eq!(
            report(&Settlement::Admitted, &["live"]),
            ("admissible", live.clone())
        );
        // Startup cannot read the identity either.
        assert_eq!(report(&unknown, &[]), ("unverified", vec![]));
        assert_eq!(report(&unknown, &["live"]), ("unverified", live));
    }

    async fn assert_restore_hub_hydrates_experiment_overrides(store: &super::Store) {
        use super::{Hub, restore_hub_from_store};
        use crate::store::experiments::{
            CommitProposalInput, CreateProposalInput, EndpointReadiness, ExperimentActorKind,
            ExperimentPolicyFloors, ExperimentSpec, ProposalAction, SessionEnrollmentInput,
        };

        let owner = "0123456789abcdef0123456789abcdef";
        store
            .insert_user(&crate::store::ProductUser {
                id: owner.into(),
                username: "alice".into(),
                password_algo: "fixture".into(),
                password_hash: "unused".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                disabled_at_ms: None,
            })
            .await
            .unwrap();
        let spec: ExperimentSpec = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "id": "restore-exp-v1",
            "name": "Restore Test",
            "layer": "cowboy_mcp",
            "seed": "restore-seed",
            "preregistration": {
                "primary_metric": "mcp_calls_per_session",
                "planned_cells": [{ "provider": "codex", "model": "*" }]
            },
            "arms": [
                {
                    "id": "control",
                    "role": "control",
                    "weight_bps": 5000,
                    "overrides": { "cowboy_mcp": { "profile": "v1_current" } }
                },
                {
                    "id": "treatment",
                    "role": "treatment",
                    "weight_bps": 5000,
                    "overrides": { "cowboy_mcp": { "profile": "v2_compact" } }
                }
            ],
            "targeting": { "providers": ["codex"] }
        }))
        .unwrap();
        let floors = ExperimentPolicyFloors {
            enabled: true,
            max_active_experiments: 8,
            hard_min_sessions_per_arm: 5,
            hard_min_days: 1,
            hard_srm_alpha: 0.001,
        };
        let created = store
            .create_experiment(
                owner,
                &spec,
                floors,
                ExperimentActorKind::HumanUi,
                None,
                r#"{"kind":"human"}"#,
                None,
                "restore test",
            )
            .await
            .unwrap();
        let prop = store
            .create_experiment_proposal(&CreateProposalInput {
                proposal_id: "prop-restore-1".into(),
                experiment_id: created.id.clone(),
                owner_user_id: owner.into(),
                expected_revision: created.revision,
                spec_sha256: created.spec_sha256.clone(),
                transition_action: ProposalAction::Start,
                payload_json: "{}".into(),
                proposer_kind: ExperimentActorKind::HumanUi,
                proposer_session_id: None,
                origin_principal_json: r#"{"kind":"human"}"#.into(),
            })
            .await
            .unwrap();
        store
            .commit_experiment_proposal(&CommitProposalInput {
                proposal_id: prop.proposal_id,
                owner_user_id: owner.into(),
                approver_kind: ExperimentActorKind::HumanUi,
                operation_id: "op-restore-1".into(),
                reason: "start".into(),
                floors,
            })
            .await
            .unwrap();

        let make_meta = |id: &str| {
            crate::core::Hub::prepare_session(crate::core::SessionRegistration {
                id: id.into(),
                provider: "codex".into(),
                provider_account_id: Default::default(),
                provider_version: "1".into(),
                provider_generation_digest: "gen".into(),
                provider_auth_generation: None,
                provider_behavior: None,
                machine_id: "hawk".into(),
                workspace_id: None,
                workspace_name: None,
                workspace_source_path: None,
                execution_binding: None,
                cwd: "/tmp".into(),
                title: id.into(),
                origin: crate::core::SessionOrigin::Web,
                system: false,
                owner_user_id: Some(owner.into()),
                owner_username: Some("alice".into()),
            })
        };

        let mut readiness = std::collections::BTreeMap::new();
        readiness.insert("cowboy_mcp:v1_current".into(), EndpointReadiness::ready());
        readiness.insert("cowboy_mcp:v2_compact".into(), EndpointReadiness::ready());
        let enrolled = make_meta("sess-restore-enrolled");
        let assignments = store
            .insert_session_with_enrollment(
                &enrolled,
                Some(&SessionEnrollmentInput {
                    enabled: true,
                    endpoint_readiness: readiness,
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        assert_eq!(assignments.len(), 1);
        assert_eq!(assignments[0].assignment_prob_bps, Some(5000));
        let expected_profile = if assignments[0].arm_id.as_deref() == Some("treatment") {
            "v2_compact"
        } else {
            "v1_current"
        };

        let mut missing_readiness = std::collections::BTreeMap::new();
        missing_readiness.insert("cowboy_mcp:v1_current".into(), EndpointReadiness::ready());
        missing_readiness.insert(
            "cowboy_mcp:v2_compact".into(),
            EndpointReadiness::unavailable("machine_protocol_upgrade_required"),
        );
        let ineligible = make_meta("sess-restore-ineligible");
        store
            .insert_session_with_enrollment(
                &ineligible,
                Some(&SessionEnrollmentInput {
                    enabled: true,
                    endpoint_readiness: missing_readiness,
                    ..Default::default()
                }),
            )
            .await
            .unwrap();

        let hub = Hub::new();
        restore_hub_from_store(store, &hub).await.unwrap();
        let restored_overrides = hub
            .session_experiment_overrides("sess-restore-enrolled")
            .expect("active session experiment overrides must hydrate on startup");
        assert_eq!(
            restored_overrides.cowboy_mcp_profile.as_deref(),
            Some(expected_profile)
        );
        assert!(
            hub.session_experiment_overrides("sess-restore-ineligible")
                .is_none()
        );

        // Single-query atomic admission distinguishes unassigned, active, and fenced
        // rows cleanly across both SQLite and live PostgreSQL (including INT4 safety_fenced).
        assert_eq!(
            store
                .effective_session_experiment_admission(
                    "sess-restore-ineligible",
                    crate::store::experiments::ExperimentLayer::CowboyMcp,
                )
                .await
                .unwrap(),
            crate::store::experiments::SessionExperimentAdmission::Unassigned
        );
        assert!(matches!(
            store
                .effective_session_experiment_admission(
                    "sess-restore-enrolled",
                    crate::store::experiments::ExperimentLayer::CowboyMcp,
                )
                .await
                .unwrap(),
            crate::store::experiments::SessionExperimentAdmission::Active(rec)
                if rec.session_id == "sess-restore-enrolled"
                    && rec.assignment_prob_bps == Some(5000)
        ));
        store
            .halt_experiment_safety(
                owner,
                &created.id,
                &serde_json::json!({"layer": "cowboy_mcp"}),
                ExperimentActorKind::HumanUi,
                None,
                r#"{"kind":"human"}"#,
                "verify atomic fenced admission",
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .effective_session_experiment_admission(
                    "sess-restore-enrolled",
                    crate::store::experiments::ExperimentLayer::CowboyMcp,
                )
                .await
                .unwrap(),
            crate::store::experiments::SessionExperimentAdmission::Fenced
        );
    }

    #[tokio::test]
    async fn restore_hub_hydrates_active_session_experiment_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("restore.sqlite");
        let url = format!("sqlite:///{}?mode=rwc", db.display());
        let store = super::Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        assert_restore_hub_hydrates_experiment_overrides(&store).await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_restore_hub_hydrates_randomized_experiment_assignments() {
        let url = std::env::var("COWBOY_TEST_POSTGRES_URL")
            .expect("COWBOY_TEST_POSTGRES_URL must be set for postgres tests");
        let dir = tempfile::tempdir().unwrap();
        let store = super::Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        assert_restore_hub_hydrates_experiment_overrides(&store).await;
    }
}

#[cfg(test)]
#[test]
fn peer_watch_restore_prunes_only_advisory_queue_rows() {
    use crate::core::QueuedMessage;
    use crate::prompt_origin::DeliveryOrigin;
    let notice = |cmid: &str, source: &str| QueuedMessage {
        id: "q1".into(),
        text: "notice".into(),
        content: vec![],
        cmid: Some(cmid.into()),
        schedule: None,
        origin: Some(DeliveryOrigin::cowboy(source)),
        initiator: None,
        explicit: None,
    };
    assert!(is_peer_reminder(&notice(
        "session-notice:target:brief:r1",
        "session_notice"
    )));
    assert!(!is_peer_reminder(&notice(
        "session-notice:target:brief:restart",
        "session_notice"
    )));
    assert!(!is_peer_reminder(&notice(
        "session-notice:target:brief:r1",
        "unknown"
    )));
}
