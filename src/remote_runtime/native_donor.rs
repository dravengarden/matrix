//! Native credential donor command preparation, strict idle cutover checks,
//! and durable runtime auth-expiration attribution.
#[cfg(test)]
use super::Hub;
use super::{
    CoreCommand, Result, RuntimeEvent, Shared, StartSession, WorkerSnapshot, WorkerState,
    native_admission, protocol_gate,
};

#[cfg(test)]
pub(super) fn projected_provider_auth_failure(
    hub: &Hub,
    session_id: &str,
    event: &RuntimeEvent,
) -> Option<(String, crate::provider_account::ProviderAccountId, u64)> {
    let RuntimeEvent::Status {
        detail: Some(detail),
        ..
    } = event
    else {
        return None;
    };
    if !crate::provider_behavior::is_provider_auth_required_error(detail) {
        return None;
    }
    let meta = hub.session_info(session_id)?.meta;
    Some((
        meta.provider,
        meta.provider_account_id,
        meta.provider_auth_generation?,
    ))
}

/// Complete idleness predicate before retiring or replacing a live native
/// worker for credential donor cutover: no active turn, no pending
/// permissions, no active native cycle, no worker pins, connected owner,
/// non-empty epoch, and no reset already in flight.
pub(super) fn worker_is_strictly_idle_for_donor_cutover(
    shared: &Shared,
    worker: &WorkerSnapshot,
) -> bool {
    worker.state == WorkerState::Running
        && worker.current_turn_id.is_none()
        && worker.pending_permissions.is_empty()
        && !worker.native_cycle_active
        && worker.native_cycle_id.is_none()
        && !worker.has_worker_pins()
        && worker.has_connected_owner()
        && !worker.worker_epoch.is_empty()
        && !shared.resetting.lock().contains(&worker.session_id)
}

/// Preflight check executed in `send_pending` BEFORE stamping a prompt's
/// `expected_worker_epoch` or recording managed-notice dispatch provenance.
///
/// If an unattempted prompt targets an idle native-only worker whose effective
/// credential generation is strictly older than a newer admitted compatible
/// donor, stages `reset_for_native_donor` and returns `true` so the prompt
/// stays parked (unattempted, without the departing worker's epoch) until the
/// replacement worker starts. If the stale worker is currently busy, returns
/// `true` without interrupting active work.
pub(super) async fn maybe_stage_donor_reset_before_prompt(
    shared: &Shared,
    key: &str,
    version: u64,
    command: &CoreCommand,
) -> bool {
    let CoreCommand::Prompt { session_id, .. } = command else {
        return false;
    };
    if shared.attempted_sends.lock().contains(key)
        || shared.pending.lock().version(key) != Some(version)
    {
        return false;
    }
    let Some(worker) = shared.workers.lock().get(session_id).cloned() else {
        return false;
    };
    let Some(launch) = worker.launch.as_ref() else {
        return false;
    };
    if launch.provider_account_id.is_default()
        || !crate::provider_account::native_only(&launch.provider)
        || crate::account_controls::keeps_conversation_across_sign_ins(&launch.provider)
    {
        return false;
    }
    let effective = launch
        .provider_credential_auth_generation
        .or(launch.provider_auth_generation)
        .unwrap_or(0);
    let Some(meta) = shared.hub.session_info(session_id).map(|info| info.meta) else {
        return false;
    };
    let Some(owner) = meta.owner_user_id.as_deref() else {
        return false;
    };
    let Some((machine, store)) = shared.native_store.lock().clone() else {
        return false;
    };
    if meta.machine_id != machine {
        return false;
    }
    let Ok(Some((operation, completion))) = store
        .native_login_for_registered_session(owner, &meta.id)
        .await
    else {
        return false;
    };
    let donor = store
        .with_native_session_launch_binding(owner, &operation, &completion, &meta, |donor| {
            std::future::ready(Ok(donor))
        })
        .await
        .ok()
        .flatten();
    let Some(donor) = donor.filter(|donor| *donor > effective) else {
        return false;
    };
    if shared.machine_protocol < crate::machine_protocol::NATIVE_CREDENTIAL_DONOR_PROTOCOL_VERSION {
        return false;
    }
    if worker_is_strictly_idle_for_donor_cutover(shared, &worker)
        && shared.pending.lock().version(key) == Some(version)
        && !shared.attempted_sends.lock().contains(key)
    {
        super::reset_lifecycle::reset_for_native_donor(shared, session_id, donor);
    }
    true
}

/// Apply a DB-admitted native credential donor generation to an outbound
/// launch or turn-boundary prompt command.
///
/// Returns `Ok(Some(donor))` when an idle live worker holds an older credential
/// lineage and must be reset onto `donor` before delivering the prompt, or
/// `Ok(Some(0))` when a busy/unidle stale worker must finish first.
pub(super) fn apply_native_donor_to_command(
    shared: &Shared,
    command: &mut CoreCommand,
    donor: Option<u64>,
) -> Result<Option<u64>> {
    let Some(donor) = donor else {
        if let Some(session) = protocol_gate::command_start_session_mut(command) {
            session.provider_credential_auth_generation = None;
        }
        return Ok(None);
    };
    anyhow::ensure!(
        shared.machine_protocol
            >= crate::machine_protocol::NATIVE_CREDENTIAL_DONOR_PROTOCOL_VERSION,
        "machine_runtime_upgrade_required"
    );
    if let Some(session) = protocol_gate::command_start_session_mut(command) {
        session.provider_credential_auth_generation = Some(donor);
        return Ok(None);
    }
    if let CoreCommand::Prompt { session_id, .. } = command {
        let stale_worker = shared.workers.lock().get(session_id).and_then(|worker| {
            let launch = worker.launch.as_ref()?;
            let effective = launch
                .provider_credential_auth_generation
                .or(launch.provider_auth_generation)
                .unwrap_or(0);
            (effective < donor).then_some(worker_is_strictly_idle_for_donor_cutover(shared, worker))
        });
        if let Some(idle) = stale_worker {
            return Ok(Some(if idle { donor } else { 0 }));
        }
    }
    Ok(None)
}

/// Report a projected runtime or pre-launch provider auth failure.
/// Named native-only accounts (like Claude Code) do not use a Service vault;
/// durable renewal persistence for worker events happens asynchronously before
/// event `Ack` in `persist_native_auth_expired_before_ack`.
pub(super) fn mark_projected_provider_auth_expired(
    shared: &Shared,
    session_id: &str,
    event: &RuntimeEvent,
) {
    let RuntimeEvent::Status {
        detail: Some(detail),
        ..
    } = event
    else {
        return;
    };
    // The sign-in of an account that is off is nobody's business.
    if !crate::provider_behavior::is_provider_auth_required_error(detail)
        || shared.hub.off_turn(session_id).is_some()
    {
        return;
    }
    let Some(meta) = shared.hub.session_info(session_id).map(|info| info.meta) else {
        return;
    };
    if !meta.provider_account_id.is_default()
        && crate::provider_account::native_only(&meta.provider)
    {
        return;
    }
    let Some(provider_auth) = shared.provider_auth.as_ref() else {
        return;
    };
    let Some(generation) = meta.provider_auth_generation else {
        return;
    };
    let scope = native_admission::credential_scope(
        shared,
        provider_auth,
        &meta.provider_account_id,
        &meta.provider,
    );
    match scope.and_then(|scope| scope.mark_expired(&meta.provider, generation)) {
        Ok(Some(status)) => tracing::warn!(
            session = session_id,
            provider = %meta.provider,
            auth_generation = generation,
            authentication_state = ?status.authentication_state,
            "Agent rejected the projected Provider credentials"
        ),
        Ok(None) => tracing::debug!(
            session = session_id,
            provider = %meta.provider,
            auth_generation = generation,
            "ignoring stale Provider credential rejection"
        ),
        Err(error) => tracing::error!(
            session = session_id,
            provider = %meta.provider,
            auth_generation = generation,
            %error,
            "persisting expired Provider authentication state"
        ),
    }
}

/// The credential generation the session's worker was launched with.
pub(super) fn launch_generation(
    shared: &Shared,
    session_id: &str,
    explicit_launch: Option<&StartSession>,
) -> Option<u64> {
    explicit_launch
        .and_then(|launch| {
            launch
                .provider_credential_auth_generation
                .or(launch.provider_auth_generation)
        })
        .or_else(|| {
            shared
                .workers
                .lock()
                .get(session_id)
                .and_then(|worker| worker.launch.as_ref())
                .and_then(|launch| {
                    launch
                        .provider_credential_auth_generation
                        .or(launch.provider_auth_generation)
                })
        })
        .or_else(|| {
            shared
                .declarations
                .lock()
                .get(session_id)
                .and_then(|launch| {
                    launch
                        .provider_credential_auth_generation
                        .or(launch.provider_auth_generation)
                })
        })
}

fn resolve_native_expiry_notification(
    shared: &Shared,
    session_id: &str,
    explicit_launch: Option<&StartSession>,
    observed_at_ms: Option<i64>,
) -> Option<crate::controller_hooks::NativeAuthExpiredNotification> {
    let meta = shared.hub.session_info(session_id).map(|info| info.meta)?;
    if meta.provider_account_id.is_default()
        || !crate::provider_account::native_only(&meta.provider)
    {
        return None;
    }
    let owner_user_id = meta.owner_user_id?;
    let effective_generation =
        launch_generation(shared, session_id, explicit_launch).or(meta.provider_auth_generation)?;
    if effective_generation == 0 {
        return None;
    }
    Some(crate::controller_hooks::NativeAuthExpiredNotification {
        owner_user_id,
        account_id: meta.provider_account_id,
        machine_id: meta.machine_id,
        generation: effective_generation,
        observed_at_ms: observed_at_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis()),
    })
}

/// Whether [`persist_native_auth_expired_before_ack`] may have to store this.
pub(super) fn reports_expired_auth(event: &RuntimeEvent) -> bool {
    matches!(event, RuntimeEvent::Status { detail: Some(detail), .. }
        if crate::provider_behavior::is_provider_auth_required_error(detail))
}

/// Durably persist an advisory native login renewal observation directly in the
/// Controller's `Store` BEFORE acknowledging the originating `WorkerEvent`
/// frame, eliminating detached-task crash/drop loss (M7).
pub(super) async fn persist_native_auth_expired_before_ack(
    shared: &Shared,
    session_id: &str,
    event: &RuntimeEvent,
) {
    if !reports_expired_auth(event) {
        return;
    }
    let Some(notification) = resolve_native_expiry_notification(shared, session_id, None, None)
    else {
        return;
    };
    let store = shared.native_store.lock().clone();
    if let Some((_, store)) = store
        && let Ok(Some((_, completion))) = store
            .native_login_for_generation(
                &notification.owner_user_id,
                &notification.account_id,
                &notification.machine_id,
                notification.generation,
            )
            .await
        && let Ok(recorded) = store
            .record_native_login_renewal(
                &notification.owner_user_id,
                &notification.account_id,
                &notification.machine_id,
                completion.profile.generation,
                &completion.profile.request_id,
                "native_usage_authentication_required",
                notification.observed_at_ms,
            )
            .await
    {
        if recorded {
            shared
                .hub
                .broadcast_account_usage_changed(&notification.owner_user_id);
        }
        return;
    }
    crate::controller_hooks::on_native_auth_expired(notification);
}

pub(super) fn notify_native_auth_expired_for_session(
    shared: &Shared,
    session_id: &str,
    explicit_launch: Option<&StartSession>,
    stable_observed_at_ms: Option<i64>,
) {
    if shared.hub.off_turn(session_id).is_some() {
        return;
    }
    let Some(notification) = resolve_native_expiry_notification(
        shared,
        session_id,
        explicit_launch,
        stable_observed_at_ms,
    ) else {
        return;
    };
    crate::controller_hooks::on_native_auth_expired(notification);
}
