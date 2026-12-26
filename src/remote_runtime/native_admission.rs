//! Fresh named-account admission at runtime transport boundaries: the
//! account's own Service vault, or (for a session created before its account
//! migrated) the native login binding its generation names. Neither path
//! ever falls back to the default account.
use super::*;

impl RemoteRuntime {
    pub fn attach_native_admission(&self, machine: String, store: crate::store::Store) {
        *self.shared.native_store.lock() = Some((machine, store));
    }

    pub fn attach_adoption_catalog(&self, catalog: Arc<crate::provider_catalog::ProviderCatalog>) {
        let _ = self.shared.adoption_catalog.set(catalog);
    }
}

mod awaiting_evidence;
mod off_turn;
mod portable;
mod snapshot_epochs;
mod survivor;
pub(super) use awaiting_evidence::{
    retain as retain_awaiting_evidence, retry as retry_awaiting_evidence,
};
#[cfg(any(test, feature = "test-support"))]
pub(super) use off_turn::event_for_test;
use off_turn::snapshot_admission;
use portable::{admit_portable_snapshot, portable_vault};
pub(super) use snapshot_epochs::SnapshotAdmission;
use snapshot_epochs::{
    clear_rejected_worker_epoch, clear_transient_snapshot_failure, is_rejected_worker_epoch,
    is_transient_snapshot_failure, mark_rejected_worker_epoch, mark_transient_snapshot_failure,
};

/// How a persisted named session is bound. Vault generations are issued
/// above every native generation of the account, so a session names a
/// native login only while it was registered (and not yet carried) on one.
enum Binding {
    Native(
        String,
        Box<crate::store::provider_accounts::logins::NativeCompletion>,
    ),
    Vault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EventAdmission {
    Admitted,
    Disconnected,
    Retryable { transient_store: bool },
    DefinitiveDiscard,
}

use crate::store::is_retryable_native_store_error;
use crate::store::provider_accounts::portable::PortableCall;

/// Run `action` under fresh portable admission: the owner's account lock
/// holds the exact persisted session row, the account is available and
/// serves the session Provider (its own, or one sharing its key in the same
/// vault), and the vault key is rechecked inside the lock. Disabling,
/// revocation and key commits take that lock, so none completes during a
/// bounded write or projection. Never consults the default account.
async fn with_portable<T: Send, F: std::future::Future<Output = Result<T>> + Send>(
    shared: &Shared,
    store: &crate::store::Store,
    owner: &str,
    meta: &crate::model::SessionMeta,
    call: PortableCall,
    action: impl FnOnce() -> F + Send,
) -> Result<T> {
    let (scope, credential) = portable_vault(shared, meta).context("portable_key_unavailable")?;
    let serves = |account: &crate::store::provider_accounts::Account| {
        account.provider_id == meta.provider
            || scope
                .status(&account.provider_id)
                .is_some_and(|own| own.authentication_scope == credential)
    };
    store
        .with_portable_account(
            owner,
            &meta.provider_account_id,
            crate::store::provider_accounts::portable::Use::Existing(meta),
            call,
            serves,
            || async {
                anyhow::ensure!(
                    portable_vault(shared, meta).is_some(),
                    "portable_key_unavailable"
                );
                action().await
            },
        )
        .await
}

async fn binding(
    store: &crate::store::Store,
    owner: &str,
    meta: &crate::model::SessionMeta,
) -> Result<Binding> {
    match store
        .native_login_for_registered_session(owner, &meta.id)
        .await
    {
        Ok(Some((operation, completion))) => Ok(Binding::Native(operation, Box::new(completion))),
        Ok(None) => Ok(Binding::Vault),
        Err(error) => Err(error),
    }
}

/// The Service scope that owns a session's projected credentials, for
/// recording a rejection: the root, a portable account, or a native grant.
pub(super) fn credential_scope(
    shared: &Shared,
    provider_auth: &Arc<crate::provider_service::ProviderAuthService>,
    account: &crate::provider_account::ProviderAccountId,
    provider: &str,
) -> Result<Arc<crate::provider_service::ProviderAuthService>> {
    if account.is_default() {
        return Ok(Arc::clone(provider_auth));
    }
    if let Some(scope) = provider_auth
        .existing_account(account)
        .filter(|scope| scope.status(provider).is_some())
    {
        return Ok(scope);
    }
    shared
        .auth_recipient_key
        .as_deref()
        .context("runtime has no enrolled credential recipient")
        .and_then(|key| provider_auth.existing_machine_grant(account, key))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct EventBinding {
    named: bool,
    execution_bound: bool,
}

fn event_binding(hub: &crate::core::Hub, session_id: &str) -> EventBinding {
    hub.read_runtime_binding(session_id, |meta| EventBinding {
        named: !meta.provider_account_id.is_default(),
        execution_bound: meta.execution_binding.is_some(),
    })
    .unwrap_or_default()
}

fn current_launch(
    shared: &Shared,
    meta: &crate::model::SessionMeta,
    machine: &str,
    launch: &StartSession,
) -> bool {
    shared.hub.read_runtime_binding(&meta.id, |current| {
        !current.closing
            && current.owner_user_id == meta.owner_user_id
            && current.machine_id == machine
            && matches(current, launch)
    }) == Some(true)
}

/// Events carry no launch identity. Only the currently admitted worker's
/// snapshot can supply it; an epoch from a replaced worker cannot borrow it.
pub(super) async fn event(
    shared: &Shared,
    session_id: &str,
    worker_epoch: &str,
    event: &RuntimeEvent,
    call: PortableCall,
    project: impl FnOnce() + Send,
) -> EventAdmission {
    let worker = shared.workers.lock().get(session_id).cloned();
    let binding = event_binding(&shared.hub, session_id);
    let named = binding.named
        || worker
            .as_ref()
            .and_then(|worker| worker.launch.as_ref())
            .is_some_and(|launch| !launch.provider_account_id.is_default());
    if !named {
        let fenced = shared.projection_fence.lock();
        if *fenced || shared.shutdown.load(Ordering::Acquire) {
            return EventAdmission::Disconnected;
        }
        if binding.execution_bound {
            // Finding 5: an execution-bound default-account session must only
            // project events from the exact binding-matched cached worker epoch
            // so a rejected mismatched worker cannot persist native IDs or turn
            // state onto the session.
            let Some(current) = shared.workers.lock().get(session_id).cloned() else {
                return if is_rejected_worker_epoch(shared, session_id, worker_epoch) {
                    EventAdmission::DefinitiveDiscard
                } else {
                    // Worker snapshot has not been admitted yet; keep replayable.
                    EventAdmission::Retryable {
                        transient_store: is_transient_snapshot_failure(
                            shared,
                            session_id,
                            worker_epoch,
                        ),
                    }
                };
            };
            if current.worker_epoch != worker_epoch
                || !shared.hub.matches_runtime_snapshot_binding(&current)
            {
                return EventAdmission::DefinitiveDiscard;
            }
        }
        project();
        return EventAdmission::Admitted;
    }
    if *shared.projection_fence.lock() || shared.shutdown.load(Ordering::Acquire) {
        return EventAdmission::Disconnected;
    }
    let Some(worker) = worker else {
        return if is_rejected_worker_epoch(shared, session_id, worker_epoch) {
            EventAdmission::DefinitiveDiscard
        } else {
            // Named worker snapshot has not been admitted yet (or its admission
            // failed transiently); keep this sequence replayable.
            EventAdmission::Retryable {
                transient_store: is_transient_snapshot_failure(shared, session_id, worker_epoch),
            }
        };
    };
    if worker.worker_epoch != worker_epoch {
        return EventAdmission::DefinitiveDiscard;
    }
    let projected = AtomicBool::new(false);
    let missing_worker = AtomicBool::new(false);
    let outcome = snapshot_admission(shared, &worker, Some(event), call, || {
        // Recheck after the asynchronous DB admission. Drop the cache mutex
        // before invoking `project()` because projection itself updates that
        // cache (`update_snapshot_from_event`).
        let still_current =
            shared.workers.lock().get(session_id).map(|current| {
                current.worker_epoch == worker_epoch && current.launch == worker.launch
            });
        match still_current {
            Some(true) => {
                project();
                projected.store(true, Ordering::Release);
            }
            None => missing_worker.store(true, Ordering::Release),
            Some(false) => {}
        }
    })
    .await;
    if projected.load(Ordering::Acquire) {
        EventAdmission::Admitted
    } else if missing_worker.load(Ordering::Acquire) {
        EventAdmission::Retryable {
            transient_store: is_transient_snapshot_failure(shared, session_id, worker_epoch),
        }
    } else if outcome == EventAdmission::Admitted {
        EventAdmission::DefinitiveDiscard
    } else {
        outcome
    }
}

/// Project a snapshot only while its current native binding is admitted.
/// The callback includes cache/declaration updates, not just Hub projection.
pub(super) async fn snapshot(
    shared: &Shared,
    worker: &WorkerSnapshot,
    project: impl FnOnce() + Send,
) -> bool {
    if let Err(error) = super::account_gate::record_snapshot(shared, worker).await {
        tracing::warn!(session = %worker.session_id, %error, "withholding a crashed worker's snapshot");
        mark_transient_snapshot_failure(shared, &worker.session_id, &worker.worker_epoch);
        return false;
    }
    super::refused_start::observe(shared, worker);
    let awaiting_evidence = awaiting_evidence::begin(shared, worker);
    let call = PortableCall::WorkerSnapshot;
    let outcome = snapshot_admission(shared, worker, None, call, project).await;
    if awaiting_evidence {
        awaiting_evidence::hold(shared, worker);
    }
    match outcome {
        EventAdmission::Admitted => {
            clear_transient_snapshot_failure(shared, &worker.session_id, &worker.worker_epoch);
            if shared.hub.matches_runtime_snapshot_binding(worker) {
                clear_rejected_worker_epoch(shared, &worker.session_id, &worker.worker_epoch);
            } else {
                mark_rejected_worker_epoch(shared, &worker.session_id, &worker.worker_epoch);
            }
            true
        }
        EventAdmission::DefinitiveDiscard => {
            clear_transient_snapshot_failure(shared, &worker.session_id, &worker.worker_epoch);
            mark_rejected_worker_epoch(shared, &worker.session_id, &worker.worker_epoch);
            false
        }
        EventAdmission::Retryable {
            transient_store: true,
        } => {
            mark_transient_snapshot_failure(shared, &worker.session_id, &worker.worker_epoch);
            false
        }
        EventAdmission::Disconnected
        | EventAdmission::Retryable {
            transient_store: false,
        } => false,
    }
}

async fn reconcile_uncertain_reload_rollback(
    shared: &Shared,
    store: &crate::store::Store,
    worker: &WorkerSnapshot,
    launch: &StartSession,
) -> Option<std::result::Result<crate::model::SessionMeta, EventAdmission>> {
    shared
        .hub
        .has_uncertain_provider_reload_rollback_for_worker(worker)?;
    let rollback_key = crate::core::Hub::rollback_setting_key(&worker.session_id);
    match store
        .session_provider_reload_state(&worker.session_id, &rollback_key)
        .await
    {
        Ok(Some((durable_version, durable_digest, durable_auth_generation, durable_setting))) => {
            match shared
                .hub
                .reconcile_uncertain_provider_reload_rollback_from_store(
                    worker,
                    &durable_version,
                    &durable_digest,
                    durable_auth_generation,
                    durable_setting.as_ref(),
                ) {
                crate::core::UncertainRollbackReconcile::RestoredHub => {
                    let Some(updated) = shared
                        .hub
                        .session_info(&worker.session_id)
                        .map(|info| info.meta)
                    else {
                        return Some(Err(EventAdmission::DefinitiveDiscard));
                    };
                    if matches(&updated, launch) {
                        Some(Ok(updated))
                    } else {
                        Some(Err(EventAdmission::DefinitiveDiscard))
                    }
                }
                crate::core::UncertainRollbackReconcile::StillPendingInStore => {
                    Some(Err(EventAdmission::Retryable {
                        transient_store: true,
                    }))
                }
                crate::core::UncertainRollbackReconcile::Superseded => None,
            }
        }
        Ok(None) => Some(Err(EventAdmission::DefinitiveDiscard)),
        Err(error) => {
            tracing::warn!(
                %error,
                session = %worker.session_id,
                "failed reading durable session release while reconciling uncertain rollback; keeping replayable"
            );
            Some(Err(EventAdmission::Retryable {
                transient_store: true,
            }))
        }
    }
}

async fn recover_restarted_reload_rollback(
    shared: &Shared,
    store: &crate::store::Store,
    worker: &WorkerSnapshot,
    meta: &crate::model::SessionMeta,
    launch: &StartSession,
) -> std::result::Result<crate::model::SessionMeta, EventAdmission> {
    if let Some(outcome) = reconcile_uncertain_reload_rollback(shared, store, worker, launch).await
    {
        return outcome;
    }
    if shared
        .hub
        .is_provider_reload_rollback_in_flight_for_worker(worker)
    {
        return Err(EventAdmission::Retryable {
            transient_store: true,
        });
    }
    if shared.resetting.lock().contains(&worker.session_id) {
        warn_declined_launch(meta, worker);
        return Err(EventAdmission::DefinitiveDiscard);
    }
    let Some((rollback, restored_meta)) = shared.hub.restarted_provider_reload_rollback(worker)
    else {
        warn_declined_launch(meta, worker);
        return Err(EventAdmission::DefinitiveDiscard);
    };
    match store
        .rollback_provider_reload(
            &restored_meta,
            &rollback.target_version,
            &rollback.target_digest,
        )
        .await
    {
        Ok(true) => {
            if !shared
                .hub
                .commit_restarted_provider_reload_rollback(worker, &rollback)
            {
                warn_declined_launch(meta, worker);
                return Err(EventAdmission::DefinitiveDiscard);
            }
            let Some(updated) = shared
                .hub
                .session_info(&worker.session_id)
                .map(|info| info.meta)
            else {
                return Err(EventAdmission::DefinitiveDiscard);
            };
            if !matches(&updated, launch) {
                warn_declined_launch(&updated, worker);
                return Err(EventAdmission::DefinitiveDiscard);
            }
            Ok(updated)
        }
        Ok(false) => {
            shared
                .hub
                .clear_provider_reload_rollback(&worker.session_id, &rollback.operation_id);
            warn_declined_launch(meta, worker);
            Err(EventAdmission::DefinitiveDiscard)
        }
        Err(error) if is_retryable_native_store_error(&error) => {
            tracing::warn!(
                %error,
                session = %meta.id,
                "transient error recovering persisted Provider reload rollback; withholding admission"
            );
            Err(EventAdmission::Retryable {
                transient_store: true,
            })
        }
        Err(error) => {
            tracing::warn!(
                %error,
                session = %meta.id,
                "failed recovering persisted Provider reload rollback"
            );
            Err(EventAdmission::DefinitiveDiscard)
        }
    }
}

async fn account_admission(
    shared: &Shared,
    worker: &WorkerSnapshot,
    call: PortableCall,
    project: impl FnOnce() + Send,
) -> EventAdmission {
    let meta = shared
        .hub
        .session_info(&worker.session_id)
        .map(|info| info.meta);
    let named = meta
        .as_ref()
        .is_some_and(|meta| !meta.provider_account_id.is_default())
        || worker
            .launch
            .as_ref()
            .is_some_and(|launch| !launch.provider_account_id.is_default());
    if !named {
        let fenced = shared.projection_fence.lock();
        if *fenced || shared.shutdown.load(Ordering::Acquire) {
            return EventAdmission::Disconnected;
        }
        project();
        return EventAdmission::Admitted;
    }
    let (Some(mut meta), Some(launch)) = (meta, worker.launch.as_ref()) else {
        return EventAdmission::DefinitiveDiscard;
    };
    if meta.provider_account_id.is_default() || meta.owner_user_id.is_none() {
        warn_declined_launch(&meta, worker);
        return EventAdmission::DefinitiveDiscard;
    }
    let Some((machine, store)) = shared.native_store.lock().clone() else {
        return EventAdmission::DefinitiveDiscard;
    };
    if meta.machine_id != machine {
        return EventAdmission::DefinitiveDiscard;
    }
    let mut survivor = None;
    if !matches(&meta, launch) {
        if !shared.hub.runtime_placement_allowed(&meta) {
            return EventAdmission::DefinitiveDiscard;
        }
        if matches!(call, PortableCall::WorkerSnapshot)
            && survivor::candidate(shared, &meta, worker, launch)
        {
            survivor = Some(worker);
        } else {
            match recover_restarted_reload_rollback(shared, &store, worker, &meta, launch).await {
                Ok(updated) => meta = updated,
                Err(outcome) => return outcome,
            }
        }
    }
    let Some(owner) = meta.owner_user_id.as_deref() else {
        return EventAdmission::DefinitiveDiscard;
    };
    let selection = match binding(&store, owner, &meta).await {
        Ok(selection) => selection,
        Err(error) if is_retryable_native_store_error(&error) => {
            tracing::warn!(
                %error,
                session = %meta.id,
                "transient error loading native session binding; withholding admission"
            );
            return EventAdmission::Retryable {
                transient_store: true,
            };
        }
        Err(error) => {
            tracing::error!(
                %error,
                session = %meta.id,
                "deterministic error loading native session binding; rejecting snapshot"
            );
            return EventAdmission::DefinitiveDiscard;
        }
    };
    let Binding::Native(operation, completion) = selection else {
        return admit_portable_snapshot(
            shared,
            &store,
            (owner, &machine),
            &meta,
            survivor,
            launch,
            call,
            project,
        )
        .await;
    };
    admit_native_snapshot(
        shared,
        &store,
        owner,
        &machine,
        &operation,
        &completion,
        &meta,
        survivor,
        launch,
        project,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn admit_native_snapshot(
    shared: &Shared,
    store: &crate::store::Store,
    owner: &str,
    machine: &str,
    operation: &str,
    completion: &crate::store::provider_accounts::logins::NativeCompletion,
    meta: &crate::model::SessionMeta,
    survivor: Option<&WorkerSnapshot>,
    launch: &StartSession,
    project: impl FnOnce() + Send,
) -> EventAdmission {
    let profile = &completion.profile;
    if !shared.auth_recipient_key.as_ref().is_some_and(|key| {
        crate::digest::hex_sha256(key.as_bytes()) == completion.recipient_fingerprint
    }) || meta.provider != profile.provider_id
        // A compatible later release keeps the login (see native_generation);
        // the Machine re-verifies the authentication contract at launch.
        || meta.provider_auth_generation != Some(profile.generation)
    {
        return EventAdmission::DefinitiveDiscard;
    }
    let disconnected = AtomicBool::new(false);
    match Box::pin(store.with_native_session_snapshot_binding(
        owner,
        operation,
        completion,
        meta,
        launch.provider_credential_auth_generation,
        || async {
            let fenced = shared.projection_fence.lock();
            if *fenced || shared.shutdown.load(Ordering::Acquire) {
                disconnected.store(true, Ordering::Release);
                anyhow::bail!("runtime_disconnected");
            }
            if let Some(worker) = survivor {
                survivor::reconcile(shared, meta, worker, launch, Some(profile))?;
            }
            anyhow::ensure!(
                current_launch(shared, meta, machine, launch),
                "native_session_binding_changed"
            );
            project();
            Ok(())
        },
    ))
    .await
    {
        Ok(()) => EventAdmission::Admitted,
        Err(_) if disconnected.load(Ordering::Acquire) => EventAdmission::Disconnected,
        Err(error) if is_retryable_native_store_error(&error) => EventAdmission::Retryable {
            transient_store: true,
        },
        Err(_) => EventAdmission::DefinitiveDiscard,
    }
}

/// The last worker epoch whose mismatched launch was reported, per session.
static DECLINED: std::sync::LazyLock<Mutex<HashMap<String, String>>> =
    std::sync::LazyLock::new(Default::default);

/// A declined snapshot leaves the worker unknown to this Controller, so its
/// execution requests are refused as retryable until startup times out. Say
/// so once per worker epoch instead of failing silently for minutes.
fn warn_declined_launch(meta: &crate::model::SessionMeta, worker: &WorkerSnapshot) {
    // A running worker awaiting its reload stop is expected to lag the new
    // declaration; only a starting one waits on admission it cannot get.
    let (WorkerState::Starting, Some(launch)) = (worker.state, worker.launch.as_ref()) else {
        return;
    };
    let mut declined = DECLINED.lock();
    if declined.get(&meta.id) == Some(&worker.worker_epoch) {
        return;
    }
    declined.insert(meta.id.clone(), worker.worker_epoch.clone());
    tracing::warn!(
        session = %meta.id,
        worker_epoch = %worker.worker_epoch,
        declared_version = %meta.provider_version,
        launch_version = %launch.provider_version,
        declared_auth_generation = ?meta.provider_auth_generation,
        launch_auth_generation = ?launch.provider_auth_generation,
        "starting named worker does not match the session declaration; worker is not admitted"
    );
}

fn launch(command: &CoreCommand) -> Option<&StartSession> {
    match command {
        CoreCommand::EnsureSession { session } => Some(session),
        CoreCommand::RecoverExecutionSession { session, .. }
        | CoreCommand::ReadmitAccountSession { session, .. } => Some(session),
        _ => None,
    }
}

fn matches(meta: &crate::model::SessionMeta, session: &StartSession) -> bool {
    meta.provider_version == session.provider_version
        && meta.provider_generation_digest == session.provider_generation_digest
        && matches_except_release(meta, session)
}

fn matches_except_release(meta: &crate::model::SessionMeta, session: &StartSession) -> bool {
    meta.id == session.session_id
        && meta.provider == session.provider
        && meta.provider_account_id == session.provider_account_id
        && meta.provider_auth_generation == session.provider_auth_generation
        && meta.cwd == session.cwd
        && meta.execution_binding == session.execution_binding
        && meta.system == session.system
        && meta.provider_behavior == session.provider_behavior
}

fn unchanged(before: &crate::model::SessionMeta, current: &crate::model::SessionMeta) -> bool {
    current.owner_user_id == before.owner_user_id
        && current.machine_id == before.machine_id
        && current.provider_account_id == before.provider_account_id
        && current.provider == before.provider
        && current.provider_version == before.provider_version
        && current.provider_generation_digest == before.provider_generation_digest
        && current.provider_auth_generation == before.provider_auth_generation
        && current.cwd == before.cwd
        && current.execution_binding == before.execution_binding
        && current.system == before.system
        && current.provider_behavior == before.provider_behavior
}

// Re-evaluate after queueing and after native-account awaits; a prepared launch
// is not permission to ignore a policy configured while it was waiting.
pub(super) fn mcp_launch_current(hub: &crate::core::Hub, command: &CoreCommand) -> bool {
    let Some(launch) = launch(command) else {
        return true;
    };
    hub.session_info(&launch.session_id).is_some_and(|info| {
        crate::controller_hooks::launch_mcp(hub, &info.meta)
            .is_ok_and(|plan| plan == launch.mcp_plan)
    })
}

/// A Controller restart re-declares surviving workers before its in-memory MCP
/// launch owners are recovered. That declaration is merely deferred: the
/// Machine keeps its own, and recovery rebuilds the same content-addressed plan.
/// A worker that launched with an MCP plan the session has since replaced (a
/// policy edit or Plugin release) is deferred the same way: adoption can never
/// move its plan, and the first send after its turn replaces it.
pub(super) fn declaration_denied(shared: &Shared, session: &StartSession) {
    let mcp_deferred = !mcp_launch_current(
        &shared.hub,
        &CoreCommand::EnsureSession {
            session: session.clone(),
        },
    );
    if mcp_deferred {
        tracing::info!(session = %session.session_id, "worker declaration deferred until its MCP launch owner recovers or the worker is replaced");
        return;
    }
    shared.hub.broadcast_error(
        Some(session.session_id.clone()),
        "Worker recovery admission denied".into(),
    );
}

/// Outcome of attempting to admit and write one queued `CoreCommand`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SendOutcome {
    /// Command passed admission, was marked in `attempted_sends`, and was written.
    Sent,
    /// Pre-write admission denied the command (caller should invoke `reset_admission::denied`).
    Denied,
    /// Command was removed, fenced, or disconnected before `write_broker_frame`
    /// began (`attempted_sends` was NOT marked; skip without denying).
    Skipped,
}

/// Atomically recheck shutdown, membership in `pending`, `fenced_commands`,
/// and prompt send fences right before `write_broker_frame`, then mark
/// `attempted_sends` with zero awaits between marking and writing (Round 2 #5).
/// When a launch command carries a newly resolved `provider_credential_auth_generation`,
/// updates `pending` and `declarations` atomically before write so snapshot ACK
/// matching (`snapshot_satisfies_ensure`) expects the exact donor generation sent.
/// Lock order: `config_startups` -> `recovery_fences` -> `pending` ->
/// `attempted_sends` -> `fenced_commands`.
fn reserve_for_write(
    shared: &Shared,
    expected: Option<(&str, u64)>,
    command: &CoreCommand,
) -> bool {
    let subject = super::account_gate::subject(shared, command);
    let startups = shared.config_startups.lock();
    let recovery_fences = shared.recovery_fences.lock();
    let mut pending = shared.pending.lock();
    if shared.shutdown.load(Ordering::Acquire) {
        return false;
    }
    if let Some((key, version)) = expected {
        if pending.version(key) != Some(version)
            || shared.fenced_commands.lock().contains(key)
            || matches!(command, CoreCommand::Prompt { session_id, .. }
                if startups.contains(session_id) || recovery_fences.contains_key(session_id))
        {
            return false;
        }
        // The last step that can still keep it: an attempted command may
        // already be with the worker and is only settled, never withheld.
        if let Some(meta) = &subject
            && !shared.attempted_sends.lock().contains(key)
        {
            if !super::account_gate::admits(shared, meta, command, true) {
                return false;
            }
            super::account_gate::goes(shared, meta, command);
        }
        if matches!(
            command,
            CoreCommand::EnsureSession { .. } | CoreCommand::RecoverExecutionSession { .. }
        ) {
            let _ = pending.update_if_version(key, version, command.clone());
        }
        if let CoreCommand::EnsureSession { session } = command
            && session.provider_credential_auth_generation.is_some()
            && let Some(declared) = shared.declarations.lock().get_mut(&session.session_id)
            && declared.provider_version == session.provider_version
            && declared.provider_generation_digest == session.provider_generation_digest
            && declared.provider_auth_generation == session.provider_auth_generation
            && declared.provider_account_id == session.provider_account_id
            && declared.cwd == session.cwd
        {
            declared.provider_credential_auth_generation =
                session.provider_credential_auth_generation;
        }
        if !shared.attempted_sends.lock().insert(key.to_owned()) {
            shared.retransmitted_sends.lock().insert(key.to_owned());
        }
    }
    drop(pending);
    drop(recovery_fences);
    drop(startups);
    super::btw::goes(shared, command)
}

fn send_superseded_or_disconnected(shared: &Shared, expected: Option<(&str, u64)>) -> bool {
    if shared.shutdown.load(Ordering::Acquire) {
        return true;
    }
    expected.is_some_and(|(key, version)| {
        shared.pending.lock().version(key) != Some(version)
            || shared.fenced_commands.lock().contains(key)
    })
}

/// `Denied` is a pre-write denial; `Skipped` means the command became unfitted
/// (disconnected/fenced/removed/superseded) before `write_broker_frame` began.
/// Any failure after starting a write closes the transport: partially written
/// frames must never be treated as safe rejection.
const RELOAD_PERSISTENCE_ACK_TIMEOUT: Duration = Duration::from_secs(5);

/// Enforce durable Provider reload ordering before writing reset frames to the
/// Machine socket:
/// - Adopt-only `EnsureSession` waits for the atomic
///   `ReloadProviderWithRollback` transaction to commit (R2-H7).
/// - `StopSession("reset-...")` durably persists `reload::Phase::StopAttempted`
static PERSISTENCE_RETRY_SCHEDULED: std::sync::LazyLock<Mutex<HashSet<String>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashSet::new()));

const PERSISTENCE_RETRY_DELAY: Duration = Duration::from_millis(250);

/// Schedule one deduplicated bounded retry wake for a session whose reload
/// persistence phase write could not be queued or whose ambiguous store error
/// still awaits SQL reconciliation (R3-M14).
fn schedule_reset_persistence_retry(shared: &Shared, session_id: &str) {
    if !PERSISTENCE_RETRY_SCHEDULED
        .lock()
        .insert(session_id.to_owned())
    {
        return;
    }
    let notify = shared.notify.clone();
    let sid = session_id.to_owned();
    tokio::spawn(async move {
        tokio::time::sleep(PERSISTENCE_RETRY_DELAY).await;
        PERSISTENCE_RETRY_SCHEDULED.lock().remove(&sid);
        let _ = notify.send(());
    });
}

/// What becomes of the command of the reload `operation`, which storage did not
/// take. Another one to the same release may have begun meanwhile. A denial
/// cancels by release, so it would hit that one; the command waits until the
/// declaration of the newer one replaces it.
fn refused_reload(shared: &Shared, session: &StartSession, operation: &str) -> SendOutcome {
    let target = (
        session.provider_version.as_str(),
        session.provider_generation_digest.as_str(),
    );
    if shared
        .hub
        .has_another_reload_to(&session.session_id, operation, target)
    {
        SendOutcome::Skipped
    } else {
        SendOutcome::Denied
    }
}

/// Reconcile an ambiguous `ReloadProviderWithRollback` error against live SQL
/// by durable `operation_id` before deciding whether Hub should proceed or
/// revert (R3-H8).
async fn reconcile_unknown_reload_commit(
    shared: &Shared,
    session: &StartSession,
    operation: &str,
    rollback_key: &str,
    reason: &str,
) -> Option<SendOutcome> {
    let session_id = session.session_id.as_str();
    let store = shared
        .native_store
        .lock()
        .as_ref()
        .map(|(_, store)| store.clone());
    let Some(store) = store else {
        tracing::warn!(
            session = %session_id,
            %reason,
            "ambiguous Provider reload commit error without live Store handle; keeping reset fenced"
        );
        schedule_reset_persistence_retry(shared, session_id);
        return Some(SendOutcome::Skipped);
    };
    match store
        .session_provider_reload_state(session_id, rollback_key)
        .await
    {
        Ok(Some((durable_version, durable_digest, _auth_gen, durable_setting))) => {
            match shared.hub.reconcile_provider_reload_commit_from_store(
                session_id,
                operation,
                &durable_version,
                &durable_digest,
                durable_setting.as_ref(),
            ) {
                crate::core::CommitReconcile::Confirmed => None,
                crate::core::CommitReconcile::NotCommitted => {
                    tracing::warn!(
                        session = %session_id,
                        %reason,
                        "reconciled ambiguous reload error against SQL: transaction did not commit; reverting Hub"
                    );
                    shared
                        .hub
                        .rollback_uncommitted_provider_reload(session_id, operation);
                    Some(refused_reload(shared, session, operation))
                }
                crate::core::CommitReconcile::Superseded => {
                    Some(refused_reload(shared, session, operation))
                }
            }
        }
        Ok(None) => Some(SendOutcome::Denied),
        Err(error) => {
            tracing::warn!(
                session = %session_id,
                %reason,
                %error,
                "failed reading SQL while reconciling ambiguous reload commit; retrying"
            );
            schedule_reset_persistence_retry(shared, session_id);
            Some(SendOutcome::Skipped)
        }
    }
}

///   and its `stop_command_id` before leaving Controller (R2-H1, R3-H8, R3-H10, R3-M14).
async fn confirm_reset_persistence_before_send(
    shared: &Shared,
    expected: Option<(&str, u64)>,
    command: &CoreCommand,
) -> Option<SendOutcome> {
    match command {
        CoreCommand::EnsureSession { session } if session.adopt_only => {
            let target = (
                session.provider_version.as_str(),
                session.provider_generation_digest.as_str(),
            );
            match shared
                .hub
                .confirm_provider_reload_committed_with_wake(
                    &session.session_id,
                    target,
                    RELOAD_PERSISTENCE_ACK_TIMEOUT,
                    Some(shared.notify.clone()),
                )
                .await
            {
                crate::core::ReloadCommitOutcome::Confirmed => {
                    send_superseded_or_disconnected(shared, expected)
                        .then_some(SendOutcome::Skipped)
                }
                crate::core::ReloadCommitOutcome::PendingRetry => Some(SendOutcome::Skipped),
                crate::core::ReloadCommitOutcome::DefinitivelyRejected { operation, reason } => {
                    tracing::warn!(
                        session = %session.session_id,
                        error = %reason,
                        "atomic Provider reload transaction definitively rejected; reverting Hub"
                    );
                    shared
                        .hub
                        .rollback_uncommitted_provider_reload(&session.session_id, &operation);
                    Some(refused_reload(shared, session, &operation))
                }
                crate::core::ReloadCommitOutcome::Unknown {
                    operation,
                    rollback_key,
                    reason,
                } => {
                    if let Some(outcome) = reconcile_unknown_reload_commit(
                        shared,
                        session,
                        &operation,
                        &rollback_key,
                        &reason,
                    )
                    .await
                    {
                        Some(outcome)
                    } else {
                        send_superseded_or_disconnected(shared, expected)
                            .then_some(SendOutcome::Skipped)
                    }
                }
            }
        }
        CoreCommand::StopSession {
            session_id,
            command_id,
        } if command_id.starts_with("reset-") => {
            match shared
                .hub
                .persist_reload_stop_attempted_with_wake(
                    session_id,
                    command_id,
                    RELOAD_PERSISTENCE_ACK_TIMEOUT,
                    Some(shared.notify.clone()),
                )
                .await
            {
                crate::core::StopAttemptOutcome::Confirmed => {
                    send_superseded_or_disconnected(shared, expected)
                        .then_some(SendOutcome::Skipped)
                }
                crate::core::StopAttemptOutcome::PendingRetry { queue_full, reason } => {
                    tracing::warn!(
                        session = %session_id,
                        %command_id,
                        queue_full,
                        %reason,
                        "reload stop-attempted phase not durably confirmed yet; withholding reset stop"
                    );
                    if queue_full {
                        schedule_reset_persistence_retry(shared, session_id);
                    }
                    Some(SendOutcome::Skipped)
                }
                crate::core::StopAttemptOutcome::DefinitivelyRejected(error) => {
                    tracing::warn!(
                        session = %session_id,
                        %command_id,
                        %error,
                        "reload stop-attempted CAS definitively rejected; withholding reset stop"
                    );
                    Some(SendOutcome::Skipped)
                }
            }
        }
        _ => None,
    }
}

#[allow(clippy::too_many_lines)]
pub(super) async fn send<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
    expected: Option<(&str, u64)>,
    mut command: CoreCommand,
) -> Result<SendOutcome> {
    if send_superseded_or_disconnected(shared, expected) {
        return Ok(SendOutcome::Skipped);
    }
    if let Some(outcome) = confirm_reset_persistence_before_send(shared, expected, &command).await {
        return Ok(outcome);
    }
    if super::adapt_command_for_peer(shared, &mut command).is_err() {
        return Ok(SendOutcome::Denied);
    }
    if matches!(
        &command,
        CoreCommand::StopSession { command_id, .. } if !command_id.starts_with("reset-")
    ) || matches!(
        command,
        CoreCommand::Cancel { .. }
            | CoreCommand::CancelSubagent { .. }
            | CoreCommand::CancelAcpTerminal { .. }
            | CoreCommand::QuiesceAccountSession { .. }
    ) {
        if !reserve_for_write(shared, expected, &command) {
            return Ok(SendOutcome::Skipped);
        }
        write_broker_frame(writer, &Frame::CoreCommand { command }).await?;
        return Ok(SendOutcome::Sent);
    }
    if let CoreCommand::DrainCrashedWorker {
        ref session_id,
        ref worker_epoch,
        ..
    } = command
    {
        // Stop-only admission: validate the session, Machine ownership, and
        // exact worker epoch independently of whether a named account can
        // currently launch (expired/revoked credentials must still allow
        // retiring an already-attached crashed worker, R20-M2).
        let Some(meta) = shared.hub.session_info(session_id).map(|info| info.meta) else {
            return Ok(SendOutcome::Denied);
        };
        if shared
            .machine_id
            .as_deref()
            .is_some_and(|machine| meta.machine_id != machine)
            || shared
                .native_store
                .lock()
                .as_ref()
                .is_some_and(|(machine, _)| meta.machine_id != *machine)
            || !super::snapshot::drain_crashed_epoch_admitted(shared, session_id, worker_epoch)
        {
            return Ok(SendOutcome::Denied);
        }
        if !reserve_for_write(shared, expected, &command) {
            return Ok(SendOutcome::Skipped);
        }
        write_broker_frame(writer, &Frame::CoreCommand { command }).await?;
        return Ok(SendOutcome::Sent);
    }
    let meta = command
        .session_id()
        .and_then(|id| shared.hub.session_info(id))
        .map(|info| info.meta);
    if command.session_id().is_some() && meta.is_none() {
        return Ok(SendOutcome::Denied);
    }
    // Recheck queued delivery at the writer, including legacy default accounts.
    if !matches!(
        command,
        CoreCommand::CancelTurn { .. }
            | CoreCommand::StopSession { .. }
            | CoreCommand::DrainSession { .. }
            | CoreCommand::HibernateSession { .. }
    ) && meta.as_ref().is_some_and(|meta| {
        !shared.hub.runtime_placement_allowed(meta)
            || shared
                .machine_id
                .as_ref()
                .is_some_and(|machine| *machine != meta.machine_id)
            || launch(&command).is_some_and(|launch| launch.provider != meta.provider)
    }) {
        return Ok(SendOutcome::Denied);
    }
    if !mcp_launch_current(&shared.hub, &command) {
        return Ok(SendOutcome::Denied);
    }
    let named = launch(&command).is_some_and(|session| !session.provider_account_id.is_default())
        || meta
            .as_ref()
            .is_some_and(|meta| !meta.provider_account_id.is_default());
    if !named {
        if !reserve_for_write(shared, expected, &command) {
            return Ok(SendOutcome::Skipped);
        }
        write_broker_frame(writer, &Frame::CoreCommand { command }).await?;
        return Ok(SendOutcome::Sent);
    }
    let Some(meta) = meta else {
        return Ok(SendOutcome::Denied);
    };
    if launch(&command).is_some_and(|session| !matches(&meta, session)) {
        return Ok(SendOutcome::Denied);
    }
    let Some(owner) = meta.owner_user_id.as_deref() else {
        return Ok(SendOutcome::Denied);
    };
    let Some((machine, store)) = shared.native_store.lock().clone() else {
        return Ok(SendOutcome::Denied);
    };
    if meta.machine_id != machine || meta.provider_account_id.is_default() {
        return Ok(SendOutcome::Denied);
    }
    let Ok(selection) = binding(&store, owner, &meta).await else {
        return Ok(if send_superseded_or_disconnected(shared, expected) {
            SendOutcome::Skipped
        } else {
            SendOutcome::Denied
        });
    };
    if send_superseded_or_disconnected(shared, expected) {
        return Ok(SendOutcome::Skipped);
    }
    let Binding::Native(operation, completion) = selection else {
        return send_portable(shared, writer, &store, owner, &meta, expected, command).await;
    };
    Box::pin(send_native(
        shared,
        writer,
        &store,
        owner,
        &operation,
        &completion,
        &meta,
        expected,
        command,
    ))
    .await
}

#[allow(clippy::too_many_arguments)]
async fn send_native_attempt<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
    store: &crate::store::Store,
    owner: &str,
    operation: &str,
    completion: &crate::store::provider_accounts::logins::NativeCompletion,
    meta: &crate::core::SessionMeta,
    expected: Option<(&str, u64)>,
    mut command: CoreCommand,
    resolve_donor: bool,
    started: &AtomicBool,
    skipped: &AtomicBool,
    recycle_donor: &Mutex<Option<u64>>,
) -> Result<()> {
    if resolve_donor {
        Box::pin(store.with_native_session_launch_binding(
            owner,
            operation,
            completion,
            meta,
            |donor| async move {
                if let Some(stale) =
                    super::native_donor::apply_native_donor_to_command(shared, &mut command, donor)?
                {
                    if stale > 0 {
                        // Clear departing worker's epoch on an unattempted prompt
                        // if a login committed after preflight stamped it (M1).
                        if let Some((key, version)) = expected
                            && !shared.attempted_sends.lock().contains(key)
                            && let CoreCommand::Prompt {
                                mut expected_worker_epoch,
                                ..
                            } = command.clone()
                            && expected_worker_epoch.take().is_some()
                        {
                            let mut cleared = command.clone();
                            if let CoreCommand::Prompt {
                                expected_worker_epoch: slot,
                                ..
                            } = &mut cleared
                            {
                                *slot = None;
                            }
                            let _ = shared
                                .pending
                                .lock()
                                .update_if_version(key, version, cleared);
                        }
                        *recycle_donor.lock() = Some(stale);
                    }
                    skipped.store(true, Ordering::Release);
                    anyhow::bail!("stale_native_worker_lineage");
                }
                validate_delivery(shared, meta, &command)?;
                if !reserve_for_write(shared, expected, &command) {
                    skipped.store(true, Ordering::Release);
                    anyhow::bail!("send_skipped");
                }
                started.store(true, Ordering::Release);
                write_broker_frame(writer, &Frame::CoreCommand { command }).await
            },
        ))
        .await
    } else {
        let existing_donor = launch(&command)
            .and_then(|session| session.provider_credential_auth_generation)
            .or_else(|| match &command {
                CoreCommand::StopSession {
                    session_id,
                    command_id,
                } if command_id.starts_with("reset-") => shared
                    .declarations
                    .lock()
                    .get(session_id)
                    .and_then(|session| session.provider_credential_auth_generation),
                _ => shared
                    .workers
                    .lock()
                    .get(&meta.id)
                    .and_then(|worker| worker.launch.as_ref())
                    .and_then(|session| session.provider_credential_auth_generation),
            });
        Box::pin(store.with_native_session_snapshot_binding(
            owner,
            operation,
            completion,
            meta,
            existing_donor,
            || async {
                validate_delivery(shared, meta, &command)?;
                if !reserve_for_write(shared, expected, &command) {
                    skipped.store(true, Ordering::Release);
                    anyhow::bail!("send_skipped");
                }
                started.store(true, Ordering::Release);
                write_broker_frame(writer, &Frame::CoreCommand { command }).await
            },
        ))
        .await
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_native<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
    store: &crate::store::Store,
    owner: &str,
    operation: &str,
    completion: &crate::store::provider_accounts::logins::NativeCompletion,
    meta: &crate::core::SessionMeta,
    expected: Option<(&str, u64)>,
    command: CoreCommand,
) -> Result<SendOutcome> {
    if !shared.auth_recipient_key.as_ref().is_some_and(|key| {
        crate::digest::hex_sha256(key.as_bytes()) == completion.recipient_fingerprint
    }) {
        return Ok(SendOutcome::Denied);
    }
    let profile = &completion.profile;
    if let CoreCommand::ReadmitAccountSession { binding, .. } = &command
        && binding.target != *profile
    {
        return Ok(SendOutcome::Denied);
    }
    if meta.provider != profile.provider_id
        || meta.provider_auth_generation != Some(profile.generation)
    {
        return Ok(SendOutcome::Denied);
    }
    // A Provider reload persists the session's new release through the
    // asynchronous store writer, and its launch can reach admission first:
    // the stored binding then still names the previous release. Give the
    // writer a moment instead of refusing the launch and stranding the
    // session in Starting.
    let resolve_donor = match &command {
        CoreCommand::EnsureSession { session } => !(expected.is_none() && session.adopt_only),
        CoreCommand::RecoverExecutionSession { .. } | CoreCommand::Prompt { .. } => true,
        _ => false,
    };
    for attempt in 1..=BINDING_ATTEMPTS {
        let started = AtomicBool::new(false);
        let skipped = AtomicBool::new(false);
        let recycle_donor = Mutex::new(None::<u64>);
        let result = send_native_attempt(
            shared,
            writer,
            store,
            owner,
            operation,
            completion,
            meta,
            expected,
            command.clone(),
            resolve_donor,
            &started,
            &skipped,
            &recycle_donor,
        )
        .await;
        if let Some(donor) = *recycle_donor.lock() {
            super::reset_lifecycle::reset_for_native_donor(shared, &meta.id, donor);
            return Ok(SendOutcome::Skipped);
        }
        match result {
            Ok(()) => return Ok(SendOutcome::Sent),
            Err(error) if started.load(Ordering::Acquire) => return Err(error),
            Err(error)
                if error
                    .chain()
                    .any(|cause| cause.to_string() == "native_login_pending") =>
            {
                schedule_reset_persistence_retry(shared, &meta.id);
                return Ok(SendOutcome::Skipped);
            }
            Err(_)
                if skipped.load(Ordering::Acquire)
                    || send_superseded_or_disconnected(shared, expected) =>
            {
                return Ok(SendOutcome::Skipped);
            }
            Err(error)
                if attempt < BINDING_ATTEMPTS
                    && error
                        .chain()
                        .any(|cause| cause.to_string() == "native_session_binding_changed") =>
            {
                let hub_matches = shared
                    .hub
                    .session_info(&meta.id)
                    .is_some_and(|info| !info.meta.closing && unchanged(meta, &info.meta));
                if !hub_matches {
                    return Ok(SendOutcome::Denied);
                }
                tokio::time::sleep(BINDING_RETRY).await;
                if send_superseded_or_disconnected(shared, expected) {
                    return Ok(SendOutcome::Skipped);
                }
            }
            Err(_) => return Ok(SendOutcome::Denied),
        }
    }
    Ok(if send_superseded_or_disconnected(shared, expected) {
        SendOutcome::Skipped
    } else {
        SendOutcome::Denied
    })
}

async fn send_portable<W: tokio::io::AsyncWrite + Unpin + Send>(
    shared: &Shared,
    writer: &mut W,
    store: &crate::store::Store,
    owner: &str,
    meta: &crate::core::SessionMeta,
    expected: Option<(&str, u64)>,
    command: CoreCommand,
) -> Result<SendOutcome> {
    // Native readmission has no meaning for a Service-held key.
    if matches!(command, CoreCommand::ReadmitAccountSession { .. }) {
        return Ok(SendOutcome::Denied);
    }
    // A Provider reload persists the session's new release through the
    // asynchronous store writer, and its launch can reach admission first:
    // the stored binding then still names the previous release. Wait briefly
    // for the FIFO writer to catch up (same bounded window as native admission)
    // instead of denying the launch in ~2ms and cancelling the reload.
    for attempt in 1..=BINDING_ATTEMPTS {
        let started = AtomicBool::new(false);
        let skipped = AtomicBool::new(false);
        let command = command.clone();
        let result = with_portable(
            shared,
            store,
            owner,
            meta,
            PortableCall::Command,
            || async {
                validate_delivery(shared, meta, &command)?;
                if !reserve_for_write(shared, expected, &command) {
                    skipped.store(true, Ordering::Release);
                    anyhow::bail!("send_skipped");
                }
                started.store(true, Ordering::Release);
                write_broker_frame(writer, &Frame::CoreCommand { command }).await
            },
        )
        .await;
        match result {
            Ok(()) => return Ok(SendOutcome::Sent),
            // Any failure after starting a write closes the transport.
            Err(error) if started.load(Ordering::Acquire) => return Err(error),
            Err(_)
                if skipped.load(Ordering::Acquire)
                    || send_superseded_or_disconnected(shared, expected) =>
            {
                return Ok(SendOutcome::Skipped);
            }
            Err(error)
                if attempt < BINDING_ATTEMPTS
                    && error
                        .chain()
                        .any(|cause| cause.to_string() == "portable_session_binding_changed") =>
            {
                let hub_matches = shared
                    .hub
                    .session_info(&meta.id)
                    .is_some_and(|info| !info.meta.closing && unchanged(meta, &info.meta));
                if !hub_matches {
                    return Ok(SendOutcome::Denied);
                }
                tokio::time::sleep(BINDING_RETRY).await;
                if send_superseded_or_disconnected(shared, expected) {
                    return Ok(SendOutcome::Skipped);
                }
            }
            Err(_) => return Ok(SendOutcome::Denied),
        }
    }
    Ok(if send_superseded_or_disconnected(shared, expected) {
        SendOutcome::Skipped
    } else {
        SendOutcome::Denied
    })
}

/// How long admission waits for a just-reloaded session's stored binding.
const BINDING_ATTEMPTS: u32 = 40;
const BINDING_RETRY: std::time::Duration = std::time::Duration::from_millis(50);

fn validate_delivery(
    shared: &Shared,
    meta: &crate::core::SessionMeta,
    command: &CoreCommand,
) -> Result<()> {
    anyhow::ensure!(
        !shared.shutdown.load(Ordering::Acquire),
        "runtime_disconnected"
    );
    let current = shared
        .hub
        .session_info(&meta.id)
        .context("session_unavailable")?
        .meta;
    anyhow::ensure!(!current.closing, "session_closing");
    anyhow::ensure!(unchanged(meta, &current), "native_session_binding_changed");
    anyhow::ensure!(
        mcp_launch_current(&shared.hub, command),
        "mcp_launch_changed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    mod survivor;

    fn deepseek_packages() -> Vec<cowboy_provider_sdk::ProviderPackage> {
        [
            include_str!("../../plugins/claude-deepseek/provider.json"),
            include_str!("../../plugins/codex-deepseek/provider.json"),
            include_str!("../../plugins/deepseek-harness/provider.json"),
        ]
        .into_iter()
        .map(|source| {
            let source: cowboy_provider_sdk::StandardProviderSource =
                serde_json::from_str(source).unwrap();
            cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
        })
        .collect()
    }

    const OWNER: &str = "0123456789abcdef0123456789abcdef";

    /// A migrated store with the owner user and an enrolled `hawk` Machine.
    async fn fixture_store(root: &std::path::Path) -> crate::store::Store {
        let url = format!("sqlite://{}", root.join("db.sqlite3").display());
        let store = crate::store::Store::connect(&url, root.join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .insert_user(&crate::store::ProductUser {
                id: OWNER.into(),
                username: "owner".into(),
                password_algo: "fixture".into(),
                password_hash: "fixture".into(),
                created_at_ms: 0,
                updated_at_ms: 0,
                disabled_at_ms: None,
            })
            .await
            .unwrap();
        let machine_key = {
            use base64::Engine as _;
            let public = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([3; 32]));
            base64::engine::general_purpose::STANDARD.encode(public.as_bytes())
        };
        let token = store
            .create_machine_enrollment("hawk", "hawk", 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&token, &format!("ssh-ed25519 {machine_key}"), &machine_key)
            .await
            .unwrap();
        store
    }

    fn meta(
        provider: &str,
        account: &crate::provider_account::ProviderAccountId,
        generation: u64,
    ) -> crate::model::SessionMeta {
        serde_json::from_value(serde_json::json!({
            "id":format!("s-{provider}"), "provider":provider, "machine_id":"hawk",
            "workspace_id":"project", "cwd":"/tmp", "title":"named", "status":"starting",
            "owner_user_id":OWNER, "provider_account_id":account,
            "provider_auth_generation":generation, "provider_version":"1.0.0",
            "provider_generation_digest":"sha256:fixture"
        }))
        .unwrap()
    }

    async fn persist(
        store: &crate::store::Store,
        session: &crate::model::SessionMeta,
    ) -> Result<()> {
        store
            .with_portable_account(
                OWNER,
                &session.provider_account_id,
                crate::store::provider_accounts::portable::Use::Insert(session),
                PortableCall::Registration,
                |_| true,
                || async { Ok(()) },
            )
            .await
    }

    async fn portable_admitted(
        shared: &Shared,
        store: &crate::store::Store,
        owner: &str,
        meta: &crate::model::SessionMeta,
    ) -> bool {
        with_portable(shared, store, owner, meta, PortableCall::Other, || async {
            Ok(())
        })
        .await
        .is_ok()
    }

    #[tokio::test]
    async fn portable_named_sessions_need_their_own_available_ready_account_key() {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let create = |provider: &str| Mutation {
            expected_revision: 0,
            change: Change::Create {
                provider_id: provider.into(),
                label: "DeepSeek".into(),
            },
        };
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(OWNER, "create", &create("claude-deepseek"))
            .await
            .unwrap()
        else {
            panic!("create");
        };
        let id = created.account_id;
        let MutationResult::Applied(unkeyed) = store
            .mutate_provider_accounts("other", "create", &create("codex-deepseek"))
            .await
            .unwrap()
        else {
            panic!("create");
        };
        let auth = Arc::new(
            crate::provider_service::ProviderAuthService::open(&root.path().join("auth")).unwrap(),
        );
        let packages = deepseek_packages();
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: "deepseek-api-key-v1".into(),
            method_id: "api-key".into(),
            values: std::collections::BTreeMap::from([("api_key".into(), "c2stbmFtZWQ=".into())]),
        };
        // The default account holds a key too; a named session never uses it.
        auth.commit_shared(&packages, &bundle, None, "codex-deepseek", Some(0))
            .unwrap();
        auth.account(&id)
            .unwrap()
            .commit_shared(&packages, &bundle, None, "claude-deepseek", Some(0))
            .unwrap();
        let mut runtime = RemoteRuntime::for_test(crate::core::Hub::new(), vec![]);
        Arc::get_mut(&mut Arc::get_mut(&mut runtime).unwrap().shared)
            .unwrap()
            .provider_auth = Some(Arc::clone(&auth));
        let shared = &runtime.shared;
        let unpersisted = meta("claude-deepseek", &id, 1);
        assert!(!portable_admitted(shared, &store, OWNER, &unpersisted).await);
        // One claude-deepseek account serves every member of its scope.
        for provider in ["claude-deepseek", "codex-deepseek", "deepseek-harness"] {
            let session = meta(provider, &id, 1);
            assert!(matches!(
                binding(&store, OWNER, &session).await,
                Ok(Binding::Vault)
            ));
            persist(&store, &session).await.unwrap();
            assert!(portable_admitted(shared, &store, OWNER, &session).await);
        }
        let session = meta("codex-deepseek", &id, 1);
        assert!(!portable_admitted(shared, &store, "other", &session).await);
        assert!(!portable_admitted(shared, &store, OWNER, &meta("codex-deepseek", &id, 2)).await);
        assert!(!portable_admitted(shared, &store, OWNER, &meta("codex-deepseek", &id, 0)).await);
        // An account without its own key is refused despite the default key.
        let other = meta("codex-deepseek", &unkeyed.account_id, 1);
        assert!(!portable_admitted(shared, &store, "other", &other).await);
        // A subscription session without a native login is vault-bound too:
        // it never falls back to the default account.
        let subscription = meta("claude-code", &id, 1);
        assert!(matches!(
            binding(&store, OWNER, &subscription).await,
            Ok(Binding::Vault)
        ));
        assert!(!portable_admitted(shared, &store, OWNER, &subscription).await);
        // A newer key keeps older sessions admitted, like the Service account.
        auth.account(&id)
            .unwrap()
            .commit_shared(&packages, &bundle, None, "claude-deepseek", Some(1))
            .unwrap();
        assert!(portable_admitted(shared, &store, OWNER, &session).await);
        let disable = Mutation {
            expected_revision: 1,
            change: Change::SetEnabled {
                id: id.clone(),
                enabled: false,
            },
        };
        store
            .mutate_provider_accounts(OWNER, "disable", &disable)
            .await
            .unwrap();
        assert!(!portable_admitted(shared, &store, OWNER, &session).await);
    }

    #[tokio::test]
    async fn an_unrecovered_mcp_owner_defers_the_restart_declaration_silently() {
        let hub = crate::core::Hub::new();
        let meta: crate::core::SessionMeta = serde_json::from_value(serde_json::json!({
            "id":"s", "provider":"codex", "machine_id":"hawk",
            "workspace_id":"project", "cwd":"/tmp", "title":"MCP", "status":"running"
        }))
        .unwrap();
        hub.project_persisted_session(meta);
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![]);
        let declaration: StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"s", "provider":"codex", "cwd":"/tmp", "generation":""
        }))
        .unwrap();
        let mut frames = hub.subscribe();
        let key = format!(
            "{}s",
            crate::core::settings_keys::SESSION_MCP_BINDINGS_PREFIX
        );
        hub.set_setting(key.clone(), serde_json::json!({"bindings":[]}));
        declaration_denied(&runtime.shared, &declaration);
        while let Ok(frame) = frames.try_recv() {
            assert!(
                !matches!(**frame, crate::core::Outbound::Error { .. }),
                "deferred"
            );
        }
        hub.set_setting(key, serde_json::Value::Null);
        declaration_denied(&runtime.shared, &declaration);
        let mut reported = false;
        while let Ok(frame) = frames.try_recv() {
            reported |= matches!(**frame, crate::core::Outbound::Error { .. });
        }
        assert!(reported);
        // A surviving worker whose plan the session has since replaced.
        let stale: StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"s", "provider":"codex", "cwd":"/tmp", "generation":"",
            "mcp_plan":{"schema":1,"command":"/bin/cowboy",
                "bindings":[{"name":"acme","descriptor":"/old.json"}]}
        }))
        .unwrap();
        declaration_denied(&runtime.shared, &stale);
        while let Ok(frame) = frames.try_recv() {
            assert!(
                !matches!(**frame, crate::core::Outbound::Error { .. }),
                "a stale plan is deferred, not reported"
            );
        }
    }

    #[tokio::test]
    async fn drain_crashed_worker_uses_stop_only_admission_when_portable_account_lacks_ready_key() {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-expired",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        // Deliberately do NOT store a Ready credential key for this portable account.
        let session = meta("codex-deepseek", &account, 1);
        let hub = crate::core::Hub::new();
        hub.project_persisted_session(session.clone());
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![]);
        *runtime.shared.native_store.lock() = Some(("hawk".into(), store.clone()));

        assert!(
            !portable_admitted(&runtime.shared, &store, OWNER, &session).await,
            "sanity: launch admission must be denied without a Ready key"
        );

        let cmd = CoreCommand::DrainCrashedWorker {
            session_id: session.id.clone(),
            command_id: "drain-expired-1".into(),
            worker_epoch: "ep-expired-1".into(),
            acknowledged_uncertain_sequence: 0,
        };
        let mut wire = Vec::new();
        let outcome = send(&runtime.shared, &mut wire, None, cmd.clone())
            .await
            .unwrap();
        assert_eq!(
            outcome,
            SendOutcome::Sent,
            "DrainCrashedWorker must pass stop-only admission even when portable account credentials expired (R20-M2)"
        );
        assert!(!wire.is_empty());

        // Wrong Machine must still be denied.
        *runtime.shared.native_store.lock() = Some(("falcon".into(), store));
        let mut denied_wire = Vec::new();
        let denied = send(&runtime.shared, &mut denied_wire, None, cmd)
            .await
            .unwrap();
        assert_eq!(denied, SendOutcome::Denied);
        assert!(denied_wire.is_empty());
    }

    #[test]
    fn event_binding_agrees_with_session_info() {
        use crate::provider_account::ProviderAccountId;
        let named =
            ProviderAccountId::try_from("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_owned()).unwrap();
        for account in [ProviderAccountId::default(), named] {
            for bound in [false, true] {
                let hub = crate::core::Hub::new();
                let mut session = meta("codex", &account, 1);
                let id = session.id.clone();
                assert_eq!(event_binding(&hub, &id), EventBinding::default());
                if bound {
                    session.execution_binding =
                        Some(crate::execution_environment::ExecutionBinding::from_record(
                            serde_json::Value::Null,
                        ));
                }
                hub.project_persisted_session(session);
                let full = hub.session_info(&id).unwrap().meta;
                assert_eq!(
                    event_binding(&hub, &id),
                    EventBinding {
                        named: !full.provider_account_id.is_default(),
                        execution_bound: full.execution_binding.is_some(),
                    }
                );
            }
        }
    }

    async fn named_event_fixture(
        root: &std::path::Path,
    ) -> (
        Arc<RemoteRuntime>,
        crate::store::Store,
        crate::model::SessionMeta,
    ) {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let store = fixture_store(root).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-named-event",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        let auth = Arc::new(
            crate::provider_service::ProviderAuthService::open(&root.join("auth")).unwrap(),
        );
        let packages = deepseek_packages();
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: "deepseek-api-key-v1".into(),
            method_id: "api-key".into(),
            values: std::collections::BTreeMap::from([("api_key".into(), "c2stbmFtZWQ=".into())]),
        };
        auth.account(&account)
            .unwrap()
            .commit_shared(&packages, &bundle, None, "codex-deepseek", Some(0))
            .unwrap();
        let mut session = meta("codex-deepseek", &account, 1);
        session.provider_behavior = Some(packages[1].manifest.runtime.behavior.clone());
        persist(&store, &session).await.unwrap();
        let hub = crate::core::Hub::new();
        hub.project_persisted_session(session.clone());
        let mut worker = super::super::tests::snapshot(&session.id);
        worker.last_runtime_seq = 0;
        let launch = worker.launch.as_mut().unwrap();
        launch.provider = session.provider.clone();
        launch.provider_version = session.provider_version.clone();
        launch.provider_generation_digest = session.provider_generation_digest.clone();
        launch.provider_account_id = session.provider_account_id.clone();
        launch.provider_auth_generation = session.provider_auth_generation;
        launch.provider_behavior = session.provider_behavior.clone();
        launch.cwd = session.cwd.clone();
        let mut runtime = RemoteRuntime::for_test(hub, vec![worker]);
        Arc::get_mut(&mut Arc::get_mut(&mut runtime).unwrap().shared)
            .unwrap()
            .provider_auth = Some(auth);
        *runtime.shared.native_store.lock() = Some(("hawk".into(), store.clone()));

        (runtime, store, session)
    }

    #[tokio::test]
    async fn admitted_named_worker_event_projects_without_deadlocking_workers_mutex() {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        use sqlx::Connection as _;
        let root = tempfile::tempdir().unwrap();
        let (runtime, store, session) = named_event_fixture(root.path()).await;
        let account = session.provider_account_id.clone();
        let hub = &runtime.shared.hub;
        let frame = |epoch: &str, runtime_seq| super::super::Frame::WorkerEvent {
            agent_no: None,
            session_id: session.id.clone(),
            worker_epoch: epoch.into(),
            runtime_seq,
            event: super::super::RuntimeEvent::TurnEnded {
                turn_id: format!("turn-{epoch}-{runtime_seq}"),
                stop_reason: "end_turn".into(),
                usage: None,
            },
            diagnostics: Vec::new(),
        };
        // Hold a separate SQLite writer until preparation finishes. Moving
        // the work into the admitted callback would deadlock this handshake.
        let url = format!("sqlite://{}", root.path().join("db.sqlite3").display());
        let mut writer = sqlx::SqliteConnection::connect(&url).await.unwrap();
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut writer)
            .await
            .unwrap();
        let ready = Arc::new(tokio::sync::Notify::new());
        let mut written = Vec::new();
        let handle = Box::pin(super::super::highwaters::PROJECTION_PREPARED.scope(
            Arc::clone(&ready),
            super::super::handle_frame(&runtime.shared, frame("epoch-1", 1), &mut written),
        ));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (result, ()) = tokio::join!(handle, async {
                ready.notified().await;
                assert!(runtime.shared.highwaters.lock().is_empty());
                sqlx::query("ROLLBACK").execute(&mut writer).await.unwrap();
            });
            result.unwrap();
        })
        .await
        .expect("preparation must precede writer acquisition and projection must not deadlock");
        assert!(!written.is_empty(), "admitted named-worker event must ACK");
        // Neither replay nor a stale worker can reuse the successful projection.
        for replay in [frame("epoch-1", 1), frame("retired", 1)] {
            super::super::handle_frame(&runtime.shared, replay, &mut written)
                .await
                .unwrap();
        }
        let revoked = store
            .mutate_provider_accounts(
                OWNER,
                "revoke-event",
                &Mutation {
                    expected_revision: 1,
                    change: Change::BeginRevocation { id: account },
                },
            )
            .await
            .unwrap();
        assert!(matches!(revoked, MutationResult::Applied(_)));
        super::super::handle_frame(&runtime.shared, frame("epoch-1", 2), &mut written)
            .await
            .unwrap();
        assert_eq!(
            runtime
                .worker_snapshot(&session.id)
                .unwrap()
                .last_runtime_seq,
            1
        );
        assert_eq!(
            runtime
                .shared
                .highwaters
                .lock()
                .get(&(session.id.clone(), "epoch-1".into())),
            Some(2)
        );
        let turn_ends = hub
            .history_page(&session.id, u64::MAX)
            .unwrap()
            .0
            .into_iter()
            .filter(|env| matches!(env.event, crate::core::Event::TurnEnd { .. }))
            .count();
        assert_eq!(turn_ends, 1);
    }

    #[tokio::test]
    async fn definitively_rejected_named_worker_discards_events_without_reconnect_loop() {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-rejected",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        let packages = deepseek_packages();
        let mut session = meta("codex-deepseek", &account, 1);
        session.provider_behavior = Some(packages[1].manifest.runtime.behavior.clone());
        persist(&store, &session).await.unwrap();
        let hub = crate::core::Hub::new();
        hub.project_persisted_session(session.clone());
        // Surviving worker reports a DIFFERENT launch cwd -> definitive snapshot rejection.
        let mut bad_worker = super::super::tests::snapshot(&session.id);
        bad_worker.worker_epoch = "epoch-bad".into();
        let launch = bad_worker.launch.as_mut().unwrap();
        launch.provider = session.provider.clone();
        launch.provider_account_id = session.provider_account_id.clone();
        launch.cwd = "/wrong-cwd".into();
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        *runtime.shared.native_store.lock() = Some(("hawk".into(), store));

        assert!(
            !runtime.snapshot_native_test(bad_worker).await,
            "mismatched named worker snapshot must be definitively rejected"
        );
        // Subsequent WorkerEvent from that rejected epoch must discard & ACK
        // without returning a reconnect error or projecting into Hub.
        let mut written = Vec::new();
        super::super::handle_frame(
            &runtime.shared,
            super::super::Frame::WorkerEvent {
                agent_no: None,
                session_id: session.id.clone(),
                worker_epoch: "epoch-bad".into(),
                runtime_seq: 1,
                event: super::super::RuntimeEvent::TurnEnded {
                    turn_id: "turn-bad".into(),
                    stop_reason: "end_turn".into(),
                    usage: None,
                },
                diagnostics: Vec::new(),
            },
            &mut written,
        )
        .await
        .expect("definitively rejected worker event must not tear down the stream");
        assert!(!written.is_empty(), "discarded event must still be ACKed");
        let turn_ends = hub
            .history_page(&session.id, u64::MAX)
            .unwrap()
            .0
            .into_iter()
            .filter(|env| matches!(env.event, crate::core::Event::TurnEnd { .. }))
            .count();
        assert_eq!(turn_ends, 0, "rejected worker event must not project");
    }

    #[tokio::test]
    async fn deterministic_binding_error_discards_named_worker_instead_of_looping() {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-corrupt-gen",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        let packages = deepseek_packages();
        // Generation 0 makes `native_login_for_registered_session` return the
        // deterministic non-sqlx error `invalid_native_generation`.
        let mut session = meta("codex-deepseek", &account, 0);
        session.provider_behavior = Some(packages[1].manifest.runtime.behavior.clone());
        store.insert_session(&session).await.unwrap();
        let hub = crate::core::Hub::new();
        hub.project_persisted_session(session.clone());
        let mut worker = super::super::tests::snapshot(&session.id);
        worker.worker_epoch = "epoch-corrupt-gen".into();
        let launch = worker.launch.as_mut().unwrap();
        launch.provider = session.provider.clone();
        launch.provider_version = session.provider_version.clone();
        launch.provider_generation_digest = session.provider_generation_digest.clone();
        launch.provider_account_id = session.provider_account_id.clone();
        launch.provider_auth_generation = session.provider_auth_generation;
        launch.provider_behavior = session.provider_behavior.clone();
        launch.cwd = session.cwd.clone();
        let runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        *runtime.shared.native_store.lock() = Some(("hawk".into(), store));

        assert!(
            !runtime.snapshot_native_test(worker).await,
            "deterministic binding error must reject snapshot"
        );
        let mut written = Vec::new();
        super::super::handle_frame(
            &runtime.shared,
            super::super::Frame::WorkerEvent {
                agent_no: None,
                session_id: session.id.clone(),
                worker_epoch: "epoch-corrupt-gen".into(),
                runtime_seq: 1,
                event: super::super::RuntimeEvent::TurnEnded {
                    turn_id: "turn-corrupt".into(),
                    stop_reason: "end_turn".into(),
                    usage: None,
                },
                diagnostics: Vec::new(),
            },
            &mut written,
        )
        .await
        .expect("deterministic binding error must discard & ACK instead of reconnecting");
        assert!(!written.is_empty(), "discarded event must still be ACKed");
        let turn_ends = hub
            .history_page(&session.id, u64::MAX)
            .unwrap()
            .0
            .into_iter()
            .filter(|env| matches!(env.event, crate::core::Event::TurnEnd { .. }))
            .count();
        assert_eq!(turn_ends, 0);
    }

    #[tokio::test]
    async fn transient_store_outage_never_caps_or_acks_across_many_reconnects() {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-transient-outage",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        let packages = deepseek_packages();
        let mut session = meta("codex-deepseek", &account, 1);
        session.provider_behavior = Some(packages[1].manifest.runtime.behavior.clone());
        persist(&store, &session).await.unwrap();
        let hub = crate::core::Hub::new();
        hub.project_persisted_session(session.clone());
        let mut worker = super::super::tests::snapshot(&session.id);
        worker.worker_epoch = "epoch-outage".into();
        let launch = worker.launch.as_mut().unwrap();
        launch.provider = session.provider.clone();
        launch.provider_version = session.provider_version.clone();
        launch.provider_generation_digest = session.provider_generation_digest.clone();
        launch.provider_account_id = session.provider_account_id.clone();
        launch.provider_auth_generation = session.provider_auth_generation;
        launch.provider_behavior = session.provider_behavior.clone();
        launch.cwd = session.cwd.clone();

        // Close the pool to force a genuine transient `sqlx::Error::PoolClosed`.
        store.close_for_test().await;
        let shared_highwaters = Arc::new(super::super::RuntimeHighwaters::new());
        let frame = super::super::Frame::WorkerEvent {
            agent_no: None,
            session_id: session.id.clone(),
            worker_epoch: "epoch-outage".into(),
            runtime_seq: 1,
            event: super::super::RuntimeEvent::TurnEnded {
                turn_id: "turn-outage".into(),
                stop_reason: "end_turn".into(),
                usage: None,
            },
            diagnostics: Vec::new(),
        };
        // Across 6 reconnects (> MAX_CROSS_RECONNECT_RETRIES), a transient store
        // outage must never cap, advance highwater, or emit an ACK.
        for cycle in 1..=6 {
            let rt = RemoteRuntime::for_test(hub.clone(), Vec::new());
            rt.attach_highwaters(Arc::clone(&shared_highwaters));
            *rt.shared.native_store.lock() = Some(("hawk".into(), store.clone()));
            assert!(
                !rt.snapshot_native_test(worker.clone()).await,
                "cycle {cycle}: snapshot admission must stay withheld during DB outage"
            );
            let mut written = Vec::new();
            assert!(
                super::super::handle_frame(&rt.shared, frame.clone(), &mut written)
                    .await
                    .is_err(),
                "cycle {cycle}: transient outage must trigger reconnect instead of capping"
            );
            assert!(
                written.is_empty(),
                "cycle {cycle}: transient outage must never emit ACK"
            );
            assert_eq!(
                shared_highwaters.get(&(session.id.clone(), "epoch-outage".into())),
                None,
                "cycle {cycle}: highwater must never advance during transient outage"
            );
        }
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn send_portable_waits_for_async_reload_persistence_and_fails_fast_on_hub_drift() {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-portable-reload-lag",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        let auth = Arc::new(
            crate::provider_service::ProviderAuthService::open(&root.path().join("auth")).unwrap(),
        );
        let packages = deepseek_packages();
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: "deepseek-api-key-v1".into(),
            method_id: "api-key".into(),
            values: std::collections::BTreeMap::from([("api_key".into(), "c2stbmFtZWQ=".into())]),
        };
        auth.account(&account)
            .unwrap()
            .commit_shared(&packages, &bundle, None, "codex-deepseek", Some(0))
            .unwrap();
        let behavior = packages[1].manifest.runtime.behavior.clone();
        let mut initial = meta("codex-deepseek", &account, 1);
        initial.provider_behavior = Some(behavior.clone());
        persist(&store, &initial).await.unwrap();

        let mut reloaded = initial.clone();
        reloaded.provider_version = "2.0.0".into();
        reloaded.provider_generation_digest = "sha256:v2".into();

        let hub = crate::core::Hub::new();
        hub.project_persisted_session(reloaded.clone());
        let mut runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        {
            let shared_mut = Arc::get_mut(&mut Arc::get_mut(&mut runtime).unwrap().shared).unwrap();
            shared_mut.provider_auth = Some(Arc::clone(&auth));
        }
        *runtime.shared.native_store.lock() = Some(("hawk".into(), store.clone()));

        let mut launch = super::super::tests::snapshot(&reloaded.id).launch.unwrap();
        launch.provider = reloaded.provider.clone();
        launch.provider_account_id = reloaded.provider_account_id.clone();
        launch.provider_version = reloaded.provider_version.clone();
        launch.provider_generation_digest = reloaded.provider_generation_digest.clone();
        launch.provider_auth_generation = reloaded.provider_auth_generation;
        launch.provider_behavior = reloaded.provider_behavior.clone();
        launch.cwd = reloaded.cwd.clone();
        launch.adopt_only = true;

        // Simulate async store_writer flushing StoreWrite::ReloadProvider 120ms later.
        let store_bg = store.clone();
        let reloaded_bg = reloaded.clone();
        let writer_task = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            store_bg.reload_provider(&reloaded_bg).await.unwrap();
        });
        let mut wire = Vec::new();
        let outcome = send(
            &runtime.shared,
            &mut wire,
            None,
            CoreCommand::EnsureSession {
                session: launch.clone(),
            },
        )
        .await
        .unwrap();
        writer_task.await.unwrap();
        assert_eq!(
            outcome,
            SendOutcome::Sent,
            "send_portable must wait for async StoreWrite::ReloadProvider instead of denying immediately"
        );
        assert!(!wire.is_empty());

        // When Hub itself drifts away while store still holds 2.0.0, send_portable
        // must fail fast instead of burning the full 2s retry window.
        let mut stale_meta = reloaded.clone();
        stale_meta.provider_version = "3.0.0".into();
        stale_meta.provider_generation_digest = "sha256:v3".into();
        let mut drifted_meta = reloaded.clone();
        drifted_meta.provider_version = "4.0.0".into();
        drifted_meta.provider_generation_digest = "sha256:v4".into();
        hub.project_persisted_session(drifted_meta);

        let mut stale_launch = launch;
        stale_launch.provider_version = stale_meta.provider_version.clone();
        stale_launch.provider_generation_digest = stale_meta.provider_generation_digest.clone();
        let started = std::time::Instant::now();
        let mut wire_drift = Vec::new();
        let outcome = send_portable(
            &runtime.shared,
            &mut wire_drift,
            &store,
            OWNER,
            &stale_meta,
            None,
            CoreCommand::EnsureSession {
                session: stale_launch,
            },
        )
        .await
        .unwrap();
        assert_eq!(outcome, SendOutcome::Denied);
        assert!(wire_drift.is_empty());
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "drifted Hub metadata must fail fast without waiting full retry budget"
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn send_portable_returns_skipped_on_shutdown_or_supersede_during_retry() {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-portable-shutdown-skip",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        let auth = Arc::new(
            crate::provider_service::ProviderAuthService::open(&root.path().join("auth")).unwrap(),
        );
        let packages = deepseek_packages();
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: "deepseek-api-key-v1".into(),
            method_id: "api-key".into(),
            values: std::collections::BTreeMap::from([("api_key".into(), "c2stbmFtZWQ=".into())]),
        };
        auth.account(&account)
            .unwrap()
            .commit_shared(&packages, &bundle, None, "codex-deepseek", Some(0))
            .unwrap();

        let mut initial = meta("codex-deepseek", &account, 1);
        initial.provider_behavior = Some(packages[1].manifest.runtime.behavior.clone());
        persist(&store, &initial).await.unwrap();

        let mut reloaded = initial.clone();
        reloaded.provider_version = "2.0.0".into();
        reloaded.provider_generation_digest = "sha256:v2".into();

        let hub = crate::core::Hub::new();
        hub.project_persisted_session(reloaded.clone());
        let mut runtime = RemoteRuntime::for_test(hub.clone(), Vec::new());
        {
            let shared_mut = Arc::get_mut(&mut Arc::get_mut(&mut runtime).unwrap().shared).unwrap();
            shared_mut.provider_auth = Some(auth);
        }
        *runtime.shared.native_store.lock() = Some(("hawk".into(), store.clone()));

        let mut launch = super::super::tests::snapshot(&reloaded.id).launch.unwrap();
        launch.provider = reloaded.provider.clone();
        launch.provider_version = reloaded.provider_version.clone();
        launch.provider_generation_digest = reloaded.provider_generation_digest.clone();
        launch.provider_account_id = reloaded.provider_account_id.clone();
        launch.provider_auth_generation = reloaded.provider_auth_generation;
        launch.provider_behavior = reloaded.provider_behavior.clone();
        launch.cwd = reloaded.cwd.clone();
        launch.adopt_only = true;

        // Trigger shutdown mid-retry AND persist the row so `validate_delivery`
        // returns `runtime_disconnected` before `reserve_for_write`: must be
        // `Skipped`, never `Denied` (F10).
        let key = format!("ensure:{}", reloaded.id);
        let version = runtime.shared.pending.lock().insert(
            key.clone(),
            CoreCommand::EnsureSession {
                session: launch.clone(),
            },
        );
        let shared_for_shutdown = Arc::clone(&runtime.shared);
        let store_for_persist = store.clone();
        let reloaded_for_persist = reloaded.clone();
        let stopper = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            store_for_persist
                .reload_provider(&reloaded_for_persist)
                .await
                .unwrap();
            shared_for_shutdown.shutdown.store(true, Ordering::Release);
        });
        let mut wire = Vec::new();
        let outcome = send_portable(
            &runtime.shared,
            &mut wire,
            &store,
            OWNER,
            &reloaded,
            Some((&key, version)),
            CoreCommand::EnsureSession {
                session: launch.clone(),
            },
        )
        .await
        .unwrap();
        stopper.await.unwrap();
        assert_eq!(
            outcome,
            SendOutcome::Skipped,
            "shutdown during retry must return Skipped, never Denied"
        );
        assert!(wire.is_empty());

        // Superseding the pending version during retry must also return Skipped.
        let mut target_v3 = reloaded.clone();
        target_v3.provider_version = "3.0.0".into();
        target_v3.provider_generation_digest = "sha256:v3".into();
        let hub2 = crate::core::Hub::new();
        assert!(hub2.project_persisted_session(target_v3.clone()));
        let mut runtime2 = RemoteRuntime::for_test(hub2, Vec::new());
        {
            let shared_mut =
                Arc::get_mut(&mut Arc::get_mut(&mut runtime2).unwrap().shared).unwrap();
            shared_mut.provider_auth = runtime.shared.provider_auth.clone();
        }
        *runtime2.shared.native_store.lock() = Some(("hawk".into(), store.clone()));
        let mut launch_v3 = launch;
        launch_v3.provider_version = "3.0.0".into();
        launch_v3.provider_generation_digest = "sha256:v3".into();
        let old_ver = runtime2.shared.pending.lock().insert(
            key.clone(),
            CoreCommand::EnsureSession {
                session: launch_v3.clone(),
            },
        );
        let shared_for_supersede = Arc::clone(&runtime2.shared);
        let key_clone = key.clone();
        let launch_clone = launch_v3.clone();
        let superseder = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            shared_for_supersede.pending.lock().insert(
                key_clone,
                CoreCommand::EnsureSession {
                    session: launch_clone,
                },
            );
        });
        let mut wire2 = Vec::new();
        let outcome2 = send_portable(
            &runtime2.shared,
            &mut wire2,
            &store,
            OWNER,
            &target_v3,
            Some((&key, old_ver)),
            CoreCommand::EnsureSession { session: launch_v3 },
        )
        .await
        .unwrap();
        superseder.await.unwrap();
        assert_eq!(outcome2, SendOutcome::Skipped);
        assert!(wire2.is_empty());
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn named_snapshot_admission_recovers_persisted_rollback_after_restart_and_holds_in_flight_events()
     {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-restart-rollback",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        let auth = Arc::new(
            crate::provider_service::ProviderAuthService::open(&root.path().join("auth")).unwrap(),
        );
        let packages = deepseek_packages();
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: "deepseek-api-key-v1".into(),
            method_id: "api-key".into(),
            values: std::collections::BTreeMap::from([("api_key".into(), "c2stbmFtZWQ=".into())]),
        };
        auth.account(&account)
            .unwrap()
            .commit_shared(&packages, &bundle, None, "codex-deepseek", Some(0))
            .unwrap();

        let old_behavior = packages[1].manifest.runtime.behavior.clone();
        let mut initial = meta("codex-deepseek", &account, 1);
        initial.provider_behavior = Some(old_behavior.clone());
        initial.agent_session_id = Some("native-thread-restart".into());
        persist(&store, &initial).await.unwrap();
        store
            .update_agent_session_id(&initial.id, Some("native-thread-restart"))
            .await
            .unwrap();
        initial.status = Status::Running;

        // Simulate Controller #1 beginning a reload: writes rollback setting +
        // target release 2.0.0 to SQLite, then crashes BEFORE reset stop reaches Machine.
        let (sink, mut store_rx) = crate::core::StoreSink::channel(
            32,
            Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub1 = crate::core::Hub::with_store(Some(sink));
        hub1.project_persisted_session(initial.clone());
        hub1.push(
            &initial.id,
            crate::core::Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"text": "keep alive"}
                }),
            },
        );
        let before = hub1.session_info(&initial.id).unwrap().meta;
        let carry = crate::core::NamedReleaseCarry {
            session_id: initial.id.clone(),
            auth_generation: 1,
            version: "2.0.0".into(),
            digest: "sha256:v2".into(),
        };
        hub1.begin_provider_reload(
            &before,
            "2.0.0",
            "sha256:v2",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        let mut persisted_rollback_setting = None;
        while let Ok(write) = store_rx.try_recv() {
            match write {
                crate::core::StoreWrite::PutSetting { key, value }
                    if key.starts_with(
                        crate::core::settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
                    ) =>
                {
                    store.put_setting(&key, &value).await.unwrap();
                    persisted_rollback_setting = Some((key, value));
                }
                crate::core::StoreWrite::ReloadProvider(meta) => {
                    store.reload_provider(&meta).await.unwrap();
                }
                crate::core::StoreWrite::ReloadProviderWithRollback {
                    meta,
                    rollback_key,
                    rollback_value,
                    ack_id,
                } => {
                    store
                        .reload_provider_with_rollback(
                            &meta,
                            Some((&rollback_key, &rollback_value)),
                        )
                        .await
                        .unwrap();
                    if let Some(id) = ack_id {
                        hub1.store_ack_sink().complete(id, Ok(true));
                    }
                    persisted_rollback_setting = Some((rollback_key, rollback_value));
                }
                _ => {}
            }
        }
        let (rollback_key, rollback_val) =
            persisted_rollback_setting.expect("rollback setting persisted before ReloadProvider");

        // Build surviving worker snapshot still running on old release 1.0.0.
        let mut worker = super::super::tests::snapshot(&initial.id);
        worker.state = super::super::WorkerState::Running;
        worker.worker_epoch = "epoch-surviving".into();
        worker.agent_session_id = Some("native-thread-restart".into());
        let launch = worker.launch.as_mut().unwrap();
        launch.provider = initial.provider.clone();
        launch.provider_version = initial.provider_version.clone();
        launch.provider_generation_digest = initial.provider_generation_digest.clone();
        launch.provider_account_id = initial.provider_account_id.clone();
        launch.provider_auth_generation = initial.provider_auth_generation;
        launch.provider_behavior = Some(old_behavior.clone());
        launch.cwd = initial.cwd.clone();
        launch.system = initial.system;

        // First verify F6: while a rollback write is in flight on Controller #1,
        // snapshot_admission classifies the surviving worker as Retryable
        // (never DefinitiveDiscard!).
        let prepared = hub1.prepare_provider_reload_rollback(
            &initial.id,
            Some(&worker),
            ("2.0.0", "sha256:v2"),
            hub1.provider_reload_operation(&initial.id).as_deref(),
            false,
            None,
        );
        let crate::core::PrepareProviderReloadRollback::Pending(prepared, _rx) = prepared else {
            panic!("expected Pending rollback");
        };
        let mut rt1 = RemoteRuntime::for_test(hub1.clone(), vec![worker.clone()]);
        {
            let shared_mut = Arc::get_mut(&mut Arc::get_mut(&mut rt1).unwrap().shared).unwrap();
            shared_mut.provider_auth = Some(Arc::clone(&auth));
        }
        *rt1.shared.native_store.lock() = Some(("hawk".into(), store.clone()));
        assert_eq!(
            snapshot_admission(&rt1.shared, &worker, None, PortableCall::Other, || {}).await,
            EventAdmission::Retryable {
                transient_store: true
            },
            "in-flight rollback must keep surviving worker events replayable instead of discarding"
        );
        hub1.abort_provider_reload_rollback(*prepared, false, false);

        // Now simulate Controller #2 after restart: fresh Hub restored from SQLite
        // (session at 2.0.0 + persisted rollback setting), empty in-memory rollback map!
        let rows = store.load_all().await.unwrap();
        let restored_meta = rows
            .into_iter()
            .find(|row| row.meta.id == initial.id)
            .unwrap()
            .meta;
        assert_eq!(restored_meta.provider_version, "2.0.0");

        let hub2 = crate::core::Hub::new();
        hub2.project_persisted_session(restored_meta);
        hub2.set_setting(rollback_key.clone(), rollback_val);

        let mut rt2 = RemoteRuntime::for_test(hub2.clone(), Vec::new());
        {
            let shared_mut = Arc::get_mut(&mut Arc::get_mut(&mut rt2).unwrap().shared).unwrap();
            shared_mut.provider_auth = Some(auth);
        }
        *rt2.shared.native_store.lock() = Some(("hawk".into(), store.clone()));

        let mut projected = false;
        let admitted = snapshot(&rt2.shared, &worker, || {
            projected = true;
        })
        .await;
        assert!(
            admitted && projected,
            "Controller restart must recover persisted rollback and admit surviving worker"
        );

        let recovered_hub = hub2.session_info(&initial.id).unwrap().meta;
        assert_eq!(recovered_hub.provider_version, initial.provider_version);
        assert_eq!(
            recovered_hub.provider_generation_digest,
            initial.provider_generation_digest
        );
        assert!(hub2.setting(&rollback_key).is_none());

        let recovered_sql = store
            .load_all()
            .await
            .unwrap()
            .into_iter()
            .find(|row| row.meta.id == initial.id)
            .unwrap()
            .meta;
        assert_eq!(recovered_sql.provider_version, initial.provider_version);
        assert_eq!(
            recovered_sql.provider_generation_digest,
            initial.provider_generation_digest
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn stop_attempted_phase_blocks_restart_rollback_and_uncertain_timeout_reconciles_from_sql()
     {
        // R2-H1: once persist_reload_stop_attempted durably marks StopAttempted,
        // restart recovery MUST NOT roll back a reset already underway.
        // R2-H2: when a rollback times out (uncertain), set_status(Crashed) MUST
        // preserve recovery intent, snapshot_admission keeps events Retryable
        // while SQL still holds target, and reconciles Hub + admits once SQL
        // commits the pre-reload binding.
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let root = tempfile::tempdir().unwrap();
        let store = fixture_store(root.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-stop-attempted",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create portable account");
        };
        let account = created.account_id;
        let auth = Arc::new(
            crate::provider_service::ProviderAuthService::open(&root.path().join("auth")).unwrap(),
        );
        let packages = deepseek_packages();
        let bundle = crate::machine_protocol::PortableCredentialBundle {
            portable_schema: "deepseek-api-key-v1".into(),
            method_id: "api-key".into(),
            values: std::collections::BTreeMap::from([("api_key".into(), "c2stbmFtZWQ=".into())]),
        };
        auth.account(&account)
            .unwrap()
            .commit_shared(&packages, &bundle, None, "codex-deepseek", Some(0))
            .unwrap();
        let old_behavior = packages[1].manifest.runtime.behavior.clone();
        let mut initial = meta("codex-deepseek", &account, 1);
        initial.provider_behavior = Some(old_behavior.clone());
        initial.agent_session_id = Some("native-thread-restart".into());
        persist(&store, &initial).await.unwrap();
        store
            .update_agent_session_id(&initial.id, Some("native-thread-restart"))
            .await
            .unwrap();
        initial.status = Status::Running;

        let (sink, mut store_rx) = crate::core::StoreSink::channel(
            32,
            Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub1 = crate::core::Hub::with_store(Some(sink));
        hub1.project_persisted_session(initial.clone());
        hub1.push(
            &initial.id,
            crate::core::Event::Update {
                update: serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"text": "keep alive"}
                }),
            },
        );
        let before = hub1.session_info(&initial.id).unwrap().meta;
        let carry = crate::core::NamedReleaseCarry {
            session_id: initial.id.clone(),
            auth_generation: 1,
            version: "2.0.0".into(),
            digest: "sha256:v2".into(),
        };
        hub1.begin_provider_reload(
            &before,
            "2.0.0",
            "sha256:v2",
            &old_behavior,
            false,
            Some(&carry),
        )
        .unwrap();
        // Drain ReloadProviderWithRollback + PutSetting/Barrier asynchronously.
        let acks = hub1.store_ack_sink();
        let store_for_writer = store.clone();
        let writer_handle = tokio::spawn(async move {
            while let Some(write) = store_rx.recv().await {
                match write {
                    crate::core::StoreWrite::ReloadProviderWithRollback {
                        meta,
                        rollback_key,
                        rollback_value,
                        ack_id,
                    } => {
                        store_for_writer
                            .reload_provider_with_rollback(
                                &meta,
                                Some((&rollback_key, &rollback_value)),
                            )
                            .await
                            .unwrap();
                        if let Some(id) = ack_id {
                            acks.complete(id, Ok(true));
                        }
                    }
                    crate::core::StoreWrite::MarkReloadStopAttempted {
                        session_id,
                        expected_target_version,
                        expected_target_digest,
                        rollback_key,
                        expected_operation_id,
                        rollback_value,
                        ack_id,
                    } => {
                        let applied = store_for_writer
                            .mark_reload_stop_attempted(
                                &session_id,
                                &rollback_key,
                                &expected_operation_id,
                                &expected_target_version,
                                &expected_target_digest,
                                &rollback_value,
                            )
                            .await
                            .unwrap();
                        if let Some(id) = ack_id {
                            acks.complete(id, Ok(applied));
                        }
                    }
                    crate::core::StoreWrite::PutSetting { key, value } => {
                        store_for_writer.put_setting(&key, &value).await.unwrap();
                    }
                    crate::core::StoreWrite::Barrier {
                        session_id: None,
                        ack_id: Some(id),
                        ..
                    } => {
                        acks.complete(id, Ok(true));
                    }
                    _ => {}
                }
            }
        });

        let stop_outcome = hub1
            .persist_reload_stop_attempted(&initial.id, "reset-r2-h1", Duration::from_secs(5))
            .await;
        assert!(matches!(
            stop_outcome,
            crate::core::StopAttemptOutcome::Confirmed
        ));

        // A second reset of the same reload is already fenced by that phase, and
        // the durable record below keeps the first stop's ID.
        assert!(matches!(
            hub1.persist_reload_stop_attempted(&initial.id, "reset-clear", Duration::from_secs(5))
                .await,
            crate::core::StopAttemptOutcome::Confirmed
        ));

        let rollback_key = format!(
            "{}{}",
            crate::core::settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
            initial.id
        );
        let persisted_stop_val = store
            .load_settings()
            .await
            .unwrap()
            .into_iter()
            .find(|(k, _)| k == &rollback_key)
            .map(|(_, v)| v)
            .expect("stop_attempted setting persisted");
        assert_eq!(
            persisted_stop_val
                .get("phase")
                .and_then(serde_json::Value::as_str),
            Some("stop_attempted")
        );
        assert_eq!(
            persisted_stop_val
                .get("stop_command_id")
                .and_then(serde_json::Value::as_str),
            Some("reset-r2-h1")
        );

        let mut worker = super::super::tests::snapshot(&initial.id);
        worker.state = super::super::WorkerState::Running;
        worker.worker_epoch = "epoch-surviving".into();
        worker.agent_session_id = Some("native-thread-restart".into());
        let launch = worker.launch.as_mut().unwrap();
        launch.provider = initial.provider.clone();
        launch.provider_version = initial.provider_version.clone();
        launch.provider_generation_digest = initial.provider_generation_digest.clone();
        launch.provider_account_id = initial.provider_account_id.clone();
        launch.provider_auth_generation = initial.provider_auth_generation;
        launch.provider_behavior = Some(old_behavior.clone());
        launch.cwd = initial.cwd.clone();
        launch.system = initial.system;

        // R2-H1: Controller #2 restarts with phase=stop_attempted; surviving
        // old worker MUST NOT trigger restart rollback.
        let reloaded_row = store
            .load_all()
            .await
            .unwrap()
            .into_iter()
            .find(|r| r.meta.id == initial.id)
            .unwrap()
            .meta;
        let hub2 = crate::core::Hub::new();
        hub2.project_persisted_session(reloaded_row);
        hub2.set_setting(rollback_key.clone(), persisted_stop_val);
        assert!(
            hub2.restarted_provider_reload_rollback(&worker).is_none(),
            "R2-H1: StopAttempted reload must NOT roll back on Controller restart"
        );

        // R2-H2: Now prepare rollback with pre_effect_stop_id matching
        // reset-r2-h1 on hub1, simulate timeout -> uncertain, then set Crashed.
        let crate::core::PrepareProviderReloadRollback::Pending(prepared, _rx) = hub1
            .prepare_provider_reload_rollback(
                &initial.id,
                Some(&worker),
                ("2.0.0", "sha256:v2"),
                hub1.provider_reload_operation(&initial.id).as_deref(),
                false,
                Some("reset-r2-h1"),
            )
        else {
            panic!("expected Pending rollback for correlated pre-effect stop");
        };
        hub1.mark_provider_reload_rollback_uncertain(&prepared);
        hub1.set_status(&initial.id, crate::core::Status::Crashed, None);
        assert!(
            hub1.has_uncertain_provider_reload_rollback_for_worker(&worker)
                .is_some(),
            "R2-H2: set_status(Crashed) must preserve uncertain rollback intent"
        );
        assert!(
            hub1.setting(&rollback_key).is_some(),
            "R2-H2: set_status(Crashed) must not wipe persisted rollback setting"
        );

        let mut rt1 = RemoteRuntime::for_test(hub1.clone(), vec![worker.clone()]);
        {
            let shared_mut = Arc::get_mut(&mut Arc::get_mut(&mut rt1).unwrap().shared).unwrap();
            shared_mut.provider_auth = Some(auth);
        }
        *rt1.shared.native_store.lock() = Some(("hawk".into(), store.clone()));

        // While SQL still holds 2.0.0, snapshot_admission stays Retryable!
        assert_eq!(
            snapshot_admission(&rt1.shared, &worker, None, PortableCall::Other, || {}).await,
            EventAdmission::Retryable {
                transient_store: true
            }
        );

        // Now FIFO writer commits the rollback in SQL (1.0.0) AFTER timeout.
        assert!(
            store
                .rollback_provider_reload(&initial, "2.0.0", "sha256:v2")
                .await
                .unwrap()
        );

        // Next snapshot_admission reconciles Hub directly from SQL and admits!
        let mut projected = false;
        assert_eq!(
            snapshot_admission(&rt1.shared, &worker, None, PortableCall::Other, || {
                projected = true;
            })
            .await,
            EventAdmission::Admitted
        );
        assert!(projected);
        let settled = hub1.session_info(&initial.id).unwrap().meta;
        assert_eq!(settled.provider_version, initial.provider_version);
        assert!(hub1.setting(&rollback_key).is_none());

        drop(rt1);
        drop(hub1);
        writer_handle.await.unwrap();
    }

    #[tokio::test]
    async fn r3_stop_attempted_fences_default_account_reconcile_and_live_slot_never_triggers_restart_rollback()
     {
        let packages = deepseek_packages();
        let old_behavior = packages[1].manifest.runtime.behavior.clone();
        let mut initial = meta(
            "codex",
            &crate::provider_account::ProviderAccountId::default(),
            0,
        );
        initial.id = "r3-default-fence".into();
        initial.status = Status::Running;
        initial.provider_version = "1.0.0".into();
        initial.provider_generation_digest = "sha256:v1".into();
        initial.provider_auth_generation = None;
        initial.provider_behavior = Some(old_behavior.clone());
        let hub_live = crate::core::Hub::new();
        hub_live.project_persisted_session(initial.clone());
        hub_live
            .begin_provider_reload(&initial, "2.0.0", "sha256:v2", &old_behavior, false, None)
            .unwrap();

        let mut old_worker = super::super::tests::snapshot(&initial.id);
        old_worker.state = super::super::WorkerState::Running;
        old_worker.worker_epoch = "epoch-old".into();
        let launch = old_worker.launch.as_mut().unwrap();
        launch.provider = "codex".into();
        launch.provider_version = "1.0.0".into();
        launch.provider_generation_digest = "sha256:v1".into();
        launch.provider_account_id = crate::provider_account::ProviderAccountId::default();
        launch.provider_auth_generation = None;
        launch.provider_behavior = Some(old_behavior.clone());
        launch.cwd = initial.cwd.clone();
        launch.system = initial.system;

        // R3-H4: live in-memory reload slot (`restored == false`) MUST NEVER be
        // misclassified as a post-restart rollback candidate!
        assert!(
            hub_live
                .restarted_provider_reload_rollback(&old_worker)
                .is_none(),
            "R3-H4: live reload slot must never trigger restarted_provider_reload_rollback"
        );

        // R3-H5: after Controller restart with phase=stop_attempted on a
        // default-account session, BOTH reconcile_provider_release and
        // matches_runtime_snapshot_binding MUST stay fenced on target 2.0.0.
        let rollback_key = format!(
            "{}{}",
            crate::core::settings_keys::SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
            initial.id
        );
        let mut target_meta = initial.clone();
        target_meta.provider_version = "2.0.0".into();
        target_meta.provider_generation_digest = "sha256:v2".into();
        let hub_restarted = crate::core::Hub::new();
        hub_restarted.project_persisted_session(target_meta);
        hub_restarted.set_setting(
            rollback_key,
            serde_json::json!({
                "operation_id": "op-r3-h5",
                "version": "1.0.0",
                "digest": "sha256:v1",
                "target_version": "2.0.0",
                "target_digest": "sha256:v2",
                "behavior": old_behavior,
                "phase": "stop_attempted",
                "stop_command_id": "reset-r3-h5"
            }),
        );
        hub_restarted.reconcile_provider_release(&old_worker);
        assert!(
            !hub_restarted.matches_runtime_snapshot_binding(&old_worker),
            "R3-H5: default-account snapshot binding must not accept old worker during StopAttempted"
        );
        assert_eq!(
            hub_restarted
                .session_info(&initial.id)
                .unwrap()
                .meta
                .provider_version,
            "2.0.0",
            "R3-H5: default-account reconcile_provider_release must not rewrite StopAttempted pin"
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn r3_ambiguous_reload_commit_and_rollback_errors_reconcile_against_sql_by_operation_id()
    {
        use crate::store::provider_accounts::{Change, Mutation, MutationResult};
        let dir = tempfile::tempdir().unwrap();
        let store = fixture_store(dir.path()).await;
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-r3-h8",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "codex-deepseek".into(),
                        label: "DeepSeek".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create account");
        };
        let account = created.account_id;
        let packages = deepseek_packages();
        let old_behavior = packages[1].manifest.runtime.behavior.clone();
        let mut initial = meta("codex-deepseek", &account, 1);
        initial.id = "r3-h8".into();
        initial.status = Status::Running;
        initial.provider_version = "1.0.0".into();
        initial.provider_generation_digest = "sha256:v1".into();
        initial.provider_behavior = Some(old_behavior.clone());
        store.insert_session(&initial).await.unwrap();

        let (store_tx, mut store_rx) = crate::core::StoreSink::channel(
            32,
            Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub = crate::core::Hub::with_store(Some(store_tx));
        hub.project_persisted_session(initial.clone());
        let carry1 = crate::core::NamedReleaseCarry {
            session_id: initial.id.clone(),
            auth_generation: 1,
            version: "2.0.0".into(),
            digest: "sha256:v2".into(),
        };
        hub.begin_provider_reload(
            &initial,
            "2.0.0",
            "sha256:v2",
            &old_behavior,
            false,
            Some(&carry1),
        )
        .unwrap();

        // Simulate an ambiguous store-writer failure AFTER SQL committed the
        // reload transaction (e.g., lost reply / network timeout).
        let acks = hub.store_ack_sink();
        let (rollback_key, rollback_val, ack_id) = loop {
            if let crate::core::StoreWrite::ReloadProviderWithRollback {
                meta,
                rollback_key,
                rollback_value,
                ack_id,
            } = store_rx.recv().await.expect("ReloadProviderWithRollback")
            {
                assert!(
                    store
                        .reload_provider_with_rollback(
                            &meta,
                            Some((&rollback_key, &rollback_value)),
                        )
                        .await
                        .unwrap()
                );
                break (rollback_key, rollback_value, ack_id.unwrap());
            }
        };
        acks.complete(ack_id, Err("simulated lost DB reply".into()));

        // Outcome MUST be Unknown (never DefinitivelyRejected!).
        let outcome = hub
            .confirm_provider_reload_committed_with_wake(
                &initial.id,
                ("2.0.0", "sha256:v2"),
                std::time::Duration::from_secs(2),
                None,
            )
            .await;
        assert!(
            matches!(outcome, crate::core::ReloadCommitOutcome::Unknown { .. }),
            "ambiguous error must return Unknown, got {outcome:?}"
        );
        // Reconciling against SQL by operation_id confirms the commit without reverting Hub!
        let (durable_ver, durable_digest, _durable_gen, durable_setting) = store
            .session_provider_reload_state(&initial.id, &rollback_key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(durable_setting.as_ref(), Some(&rollback_val));
        assert_eq!(
            hub.reconcile_provider_reload_commit_from_store(
                &initial.id,
                &hub.provider_reload_operation(&initial.id).unwrap(),
                &durable_ver,
                &durable_digest,
                durable_setting.as_ref(),
            ),
            crate::core::CommitReconcile::Confirmed
        );
        assert_eq!(
            hub.session_info(&initial.id).unwrap().meta.provider_version,
            "2.0.0"
        );

        // Now test the converse: SQL still holds old 1.0.0 with no matching
        // operation_id -> reconcile returns NotCommitted so Hub can safely revert!
        let (uncommitted_tx, mut uncommitted_rx) = crate::core::StoreSink::channel(
            32,
            Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub2 = crate::core::Hub::with_store(Some(uncommitted_tx));
        let mut initial2 = initial.clone();
        initial2.id = "r3-h8-uncommitted".into();
        store.insert_session(&initial2).await.unwrap();
        hub2.project_persisted_session(initial2.clone());
        let carry2 = crate::core::NamedReleaseCarry {
            session_id: initial2.id.clone(),
            auth_generation: 1,
            version: "2.0.0".into(),
            digest: "sha256:v2".into(),
        };
        hub2.begin_provider_reload(
            &initial2,
            "2.0.0",
            "sha256:v2",
            &old_behavior,
            false,
            Some(&carry2),
        )
        .unwrap();
        let acks2 = hub2.store_ack_sink();
        let (rk2, aid2) = loop {
            if let crate::core::StoreWrite::ReloadProviderWithRollback {
                rollback_key,
                ack_id,
                ..
            } = uncommitted_rx.recv().await.unwrap()
            {
                break (rollback_key, ack_id.unwrap());
            }
        };
        // Drop/fail WITHOUT committing to SQL.
        acks2.complete(aid2, Err("simulated connection reset".into()));
        assert!(matches!(
            hub2.confirm_provider_reload_committed_with_wake(
                &initial2.id,
                ("2.0.0", "sha256:v2"),
                std::time::Duration::from_secs(2),
                None,
            )
            .await,
            crate::core::ReloadCommitOutcome::Unknown { .. }
        ));
        let (dv2, dd2, _dg2, ds2) = store
            .session_provider_reload_state(&initial2.id, &rk2)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            hub2.reconcile_provider_reload_commit_from_store(
                &initial2.id,
                &hub2.provider_reload_operation(&initial2.id).unwrap(),
                &dv2,
                &dd2,
                ds2.as_ref(),
            ),
            crate::core::CommitReconcile::NotCommitted
        );
    }

    /// The answer to a reload may come when a person has ended it and begun
    /// another one, also to the same release.
    #[tokio::test]
    async fn a_late_refusal_spares_the_reload_that_came_after() {
        use crate::core::StoreWrite;
        const S: &str = "s";
        const NEW: (&str, &str) = ("3.6.58", "sha256:new");
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, mut writes) = crate::core::StoreSink::channel(64, health);
        let (hub, runtime, worker, _, behavior) = super::super::named_reload_fixture(S, Some(sink));
        let mut begin = || {
            let expected = hub.session_info(S).unwrap().meta;
            let carry = crate::core::NamedReleaseCarry {
                session_id: S.into(),
                auth_generation: 2,
                version: NEW.0.into(),
                digest: NEW.1.into(),
            };
            hub.begin_provider_reload(&expected, NEW.0, NEW.1, &behavior, false, Some(&carry))
                .unwrap();
            let ack = loop {
                if let StoreWrite::ReloadProviderWithRollback { ack_id, .. } =
                    writes.try_recv().unwrap()
                {
                    break ack_id.unwrap();
                }
            };
            (hub.provider_reload_operation(S).unwrap(), ack)
        };
        let mut session = worker.launch.clone().unwrap();
        session.adopt_only = true;
        session.provider_version = NEW.0.into();
        session.provider_generation_digest = NEW.1.into();
        let command = CoreCommand::EnsureSession { session };
        let acks = hub.store_ack_sink();

        let (first, first_ack) = begin();
        let send = confirm_reset_persistence_before_send(&runtime.shared, None, &command);
        tokio::pin!(send);
        assert!(futures::poll!(&mut send).is_pending());
        hub.set_status(S, crate::core::Status::Running, None);
        let (second, second_ack) = begin();
        assert_ne!(first, second);

        acks.complete(first_ack, Ok(false));
        assert_eq!(send.await, Some(SendOutcome::Skipped));
        assert_eq!(hub.provider_reload_operation(S), Some(second.clone()));
        // Nor does what storage has now decide the second by the name of the first.
        assert_eq!(
            hub.reconcile_provider_reload_commit_from_store(
                S,
                &first,
                "3.6.56",
                "sha256:old",
                None
            ),
            crate::core::CommitReconcile::Superseded
        );
        assert!(!hub.rollback_uncommitted_provider_reload(S, &first));
        assert_eq!(hub.provider_reload_operation(S), Some(second));

        // Its own refusal ends it.
        acks.complete(second_ack, Ok(false));
        assert_eq!(
            confirm_reset_persistence_before_send(&runtime.shared, None, &command).await,
            Some(SendOutcome::Denied)
        );
        assert_eq!(hub.provider_reload_operation(S), None);
    }
}
