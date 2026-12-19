//! Reset fence ownership and workspace-replacement reset staging for [`super::RemoteRuntime`].

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{
    CoreCommand, Shared, Status, notice_recovery, queue_persisted_config_for_session,
    reset_admission, snapshot,
};

pub struct ReloadFenceGuard {
    shared: Arc<Shared>,
    session_id: String,
    generation: u64,
    armed: bool,
}

impl ReloadFenceGuard {
    pub(super) fn new(shared: Arc<Shared>, session_id: String, generation: u64) -> Self {
        Self {
            shared,
            session_id,
            generation,
            armed: true,
        }
    }

    pub fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for ReloadFenceGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut resetting = self.shared.resetting.lock();
        let mut active_owners = self.shared.active_reset_owners.lock();
        if active_owners.get(&self.session_id) == Some(&self.generation) {
            active_owners.remove(&self.session_id);
            resetting.remove(&self.session_id);
            self.shared
                .active_reset_commands
                .lock()
                .remove(&self.session_id);
            self.shared
                .active_reset_ensure_versions
                .lock()
                .remove(&self.session_id);
            self.shared
                .accepted_reset_ensure_versions
                .lock()
                .remove(&self.session_id);
            self.shared
                .reset_replacements
                .lock()
                .remove(&self.session_id);
        }
    }
}

pub(super) fn begin_reset(shared: &Shared, session_id: &str) -> u64 {
    let replaced = shared
        .workers
        .lock()
        .get(session_id)
        .map_or_default(|worker| worker.worker_epoch.clone());
    let placeholder = format!(
        "pending-reset:{}",
        shared.command_counter.fetch_add(1, Ordering::Relaxed) + 1
    );
    let generation = shared.reset_generation.fetch_add(1, Ordering::AcqRel) + 1;
    shared.resetting.lock().insert(session_id.to_owned());
    shared
        .active_reset_commands
        .lock()
        .insert(session_id.to_owned(), placeholder);
    shared
        .active_reset_ensure_versions
        .lock()
        .remove(session_id);
    shared
        .accepted_reset_ensure_versions
        .lock()
        .remove(session_id);
    shared
        .active_reset_owners
        .lock()
        .insert(session_id.to_owned(), generation);
    shared
        .reset_replacements
        .lock()
        .insert(session_id.to_owned(), (replaced, None));
    generation
}

pub(super) fn reset_after_workspace_replacement(shared: &Shared, session_id: &str) {
    if !shared.hub.accepts_runtime_projection(session_id) {
        return;
    }
    let Some(mut session) = shared
        .declarations
        .lock()
        .get(session_id)
        .cloned()
        .or_else(|| {
            shared
                .workers
                .lock()
                .get(session_id)
                .and_then(|worker| worker.launch.clone())
        })
    else {
        shared.hub.set_status(
            session_id,
            Status::Crashed,
            Some("workspace changed but no replacement launch metadata is available".to_owned()),
        );
        return;
    };
    session.adopt_only = true;
    if session.generation.is_empty() {
        session.generation.clone_from(&shared.desired_generation);
    }
    begin_reset(shared, session_id);
    shared.config_startups.lock().insert(session_id.to_owned());
    shared.config_sync_epochs.lock().remove(session_id);
    shared
        .declarations
        .lock()
        .insert(session_id.to_owned(), session.clone());
    let ensure_key = format!("ensure:{session_id}");
    let value = shared.command_counter.fetch_add(1, Ordering::Relaxed);
    let command_id = format!("reset-{}-{value}", std::process::id());
    let ensure_cmd = CoreCommand::EnsureSession { session };
    let stop_cmd = CoreCommand::StopSession {
        session_id: session_id.to_owned(),
        command_id: command_id.clone(),
    };
    snapshot::capture_departing_cleanup_for_command(shared, &ensure_cmd);
    snapshot::capture_departing_cleanup_for_command(shared, &stop_cmd);
    notice_recovery::refresh_recovery_fence_for_reset(shared, session_id, &command_id);
    reset_admission::stage_reset_commands(
        shared, session_id, ensure_key, ensure_cmd, command_id, stop_cmd,
    );
    queue_persisted_config_for_session(shared, session_id, true);
    shared.hub.set_status(session_id, Status::Starting, None);
    let _ = shared.notify.send(());
}

/// Stage a reset replacement for an idle native worker whose credential
/// lineage is older than the newly admitted `donor_generation`. Parks any
/// queued prompt under `config_startups` until the replacement worker starts
/// with `provider_credential_auth_generation = Some(donor_generation)`.
/// Refreshes `agent_session_id` and `native_fork` from `Hub` so established
/// native conversations (including freshly materialized ones and completed
/// forks) are always preserved across renewal.
pub(super) fn reset_for_native_donor(shared: &Shared, session_id: &str, donor_generation: u64) {
    if !shared.hub.accepts_runtime_projection(session_id)
        || shared.resetting.lock().contains(session_id)
    {
        return;
    }
    let Some(mut session) = shared
        .declarations
        .lock()
        .get(session_id)
        .cloned()
        .or_else(|| {
            shared
                .workers
                .lock()
                .get(session_id)
                .and_then(|worker| worker.launch.clone())
        })
    else {
        return;
    };
    let agent_session_id = shared.hub.agent_session_id_for_resume(session_id);
    session.native_fork = if agent_session_id.is_none() {
        shared.hub.pending_native_fork(session_id).map(Box::new)
    } else {
        None
    };
    session.agent_session_id = agent_session_id;
    session.provider_credential_auth_generation = Some(donor_generation);
    session.adopt_only = true;
    if session.generation.is_empty() {
        session.generation.clone_from(&shared.desired_generation);
    }
    begin_reset(shared, session_id);
    shared.config_startups.lock().insert(session_id.to_owned());
    shared.config_sync_epochs.lock().remove(session_id);
    shared
        .declarations
        .lock()
        .insert(session_id.to_owned(), session.clone());
    let ensure_key = format!("ensure:{session_id}");
    let value = shared.command_counter.fetch_add(1, Ordering::Relaxed);
    let command_id = format!("reset-donor-{}-{value}", std::process::id());
    let ensure_cmd = CoreCommand::EnsureSession { session };
    let stop_cmd = CoreCommand::StopSession {
        session_id: session_id.to_owned(),
        command_id: command_id.clone(),
    };
    snapshot::capture_departing_cleanup_for_command(shared, &ensure_cmd);
    snapshot::capture_departing_cleanup_for_command(shared, &stop_cmd);
    notice_recovery::refresh_recovery_fence_for_reset(shared, session_id, &command_id);
    reset_admission::stage_reset_commands(
        shared, session_id, ensure_key, ensure_cmd, command_id, stop_cmd,
    );
    queue_persisted_config_for_session(shared, session_id, true);
    shared.hub.set_status(session_id, Status::Starting, None);
    let _ = shared.notify.send(());
}
