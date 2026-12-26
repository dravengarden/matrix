//! Session preparation, cwd migration, restore-failure hold, and worker recycling helpers.

use super::{
    Arc, PathBuf, RemoteRuntime, Status, Supervisor, refuse_trashed, resolve_session_workspace,
};
use crate::workspace::{current_project_checkout, session_belongs_to_project};

impl Supervisor {
    pub(super) fn refuse_colocated_launch(&self, session_id: &str) -> Result<(), String> {
        if let Some(info) = self.hub.session_info(session_id) {
            info.meta.require_colocated_admission()?;
        }
        Ok(())
    }

    /// Read-only deterministic preflight checks matching `reload_session`
    /// preconditions so callers can refuse and settle `Prepared -> NonDispatch`
    /// BEFORE `MarkDispatched` without mutating session state or leaking holds.
    pub fn check_reload_preflight(
        &self,
        session_id: &str,
        confirm_active_turn: bool,
    ) -> Result<(), String> {
        if self.hub.agent_advance_reserved(session_id) {
            return Err("session agent advance is pending".into());
        }
        refuse_trashed(&self.hub, session_id)?;
        let meta = self
            .hub
            .session_row(session_id)
            .ok_or_else(|| format!("unknown session {session_id:?}"))?;
        meta.require_colocated_admission()?;
        self.check_p10_runtime_gate(
            &meta.provider,
            &meta.machine_id,
            crate::admission::P10_CAP_LAUNCH,
        )?;
        if meta.awaits_workspace_preparation() && !self.has_worker(session_id) {
            return Err(if meta.status == Status::Starting {
                "session workspace is still being prepared; reload it after preparation finishes"
            } else {
                "session workspace was never prepared; send a message or Retry to prepare it"
            }
            .to_owned());
        }
        let active_turn = matches!(meta.status, Status::Busy | Status::Starting)
            && self.hub.session_has_in_flight_prompt(session_id);
        if active_turn && !confirm_active_turn {
            return Err(
                "session has an active turn; confirm reload to stop it before retrying".to_owned(),
            );
        }
        Ok(())
    }

    /// Validate a session's persisted cwd before any operation that may reuse a
    /// worker. A migrated cwd or crashed worker fences and replaces exactly that
    /// session's worker; the Matrix id and native agent session id remain
    /// unchanged. Recycling crashed workers is important when a checkout was
    /// replaced at the same pathname: the metadata still looks valid while the
    /// old app-server process holds the deleted directory inode.
    /// Split-runtime retries defer worker preparation to dispatch preflight,
    /// which must verify the target lifetime before launching any replacement.
    pub fn prepare_session(&self, session_id: &str) -> Result<bool, String> {
        let _lifecycle = self.lifecycle.lock();
        if self.should_hold_native_restore_failure(session_id) {
            return Err(crate::provider_behavior::NATIVE_RESTORE_TIMEOUT_HOLD.to_owned());
        }
        refuse_trashed(&self.hub, session_id)?;
        if let Some(info) = self.hub.session_info(session_id) {
            info.meta.require_colocated_admission()?;
            if info.meta.has_non_colocated_binding() {
                // Retry must enqueue before launching a split-runtime worker. The
                // dispatch preflight first asks the target whether its lifetime
                // survived; only target-proven loss permits a new incarnation.
                // Eagerly recycling here launches against the stale binding and
                // can crash before dispatch gets a chance to recover it.
                return Ok(false);
            }
        }
        self.prepare_session_inner(session_id)
    }

    pub(super) fn prepare_session_inner(&self, session_id: &str) -> Result<bool, String> {
        refuse_trashed(&self.hub, session_id)?;
        let migrated = self.resolve_and_persist_cwd(session_id)?;
        let session = self.hub.session_row(session_id);
        // A session whose workspace preparation failed or was interrupted
        // still points at the stable source checkout. Recycling would launch
        // a worker there, which the Machine refuses, and leave the session
        // permanently crashed. Workspace preparation owns its first launch.
        if session
            .as_ref()
            .is_some_and(crate::model::SessionMeta::awaits_workspace_preparation)
            && !self.has_worker(session_id)
        {
            return Ok(false);
        }
        let crashed = session
            .as_ref()
            .is_some_and(|meta| meta.status == Status::Crashed);
        if !migrated && !crashed {
            return Ok(false);
        }
        if crashed && !migrated && self.live_recoverable_turn_failure(session_id) {
            tracing::info!(
                session = session_id,
                "reusing live ACP worker after recoverable provider turn failure"
            );
            return Ok(false);
        }
        if crashed && !migrated {
            tracing::warn!(
                session = session_id,
                "recycling crashed worker before session resume"
            );
        }
        self.recycle_session_inner(session_id)?;
        Ok(true)
    }

    /// The Controller stopped before a Clear had replaced the worker of the
    /// cleared conversation, so the first prompt after it does. The caller has
    /// the admission for a start. Nothing else starts a worker for this.
    pub(super) fn replace_cleared_worker(&self, session_id: &str) -> Result<bool, String> {
        if self.hub.clear_pending(session_id)
            || !self
                .runtime_for_session(session_id)?
                .has_cleared_worker(session_id)
        {
            return Ok(false);
        }
        self.refuse_unprepared_workspace(session_id)?;
        self.resolve_and_persist_cwd(session_id)?;
        self.recycle_session_inner(session_id)?;
        Ok(true)
    }

    pub(super) fn resolve_and_persist_cwd(&self, session_id: &str) -> Result<bool, String> {
        let meta = self
            .hub
            .session_row(session_id)
            .ok_or_else(|| format!("unknown session {session_id:?}"))?;
        meta.require_colocated_admission()?;
        meta.require_runtime_launch()?;
        // Remote paths belong to the selected Machine and are validated by
        // its trusted-workspace boundary. Never reinterpret them against the
        // controller's local workspace layout during resume.
        if meta.machine_id != "local" {
            return Ok(false);
        }
        let stored_cwd = PathBuf::from(&meta.cwd);
        let resolved = resolve_session_workspace(&self.workspace_root, &stored_cwd)?;
        if !resolved.changed {
            return Ok(false);
        }
        self.hub
            .update_session_cwd(session_id, resolved.path.display().to_string())?;
        tracing::warn!(
            session = session_id,
            old_cwd = %meta.cwd,
            new_cwd = %resolved.path.display(),
            project = ?resolved.project,
            resume = ?meta.agent_session_id,
            "retargeting session after workspace migration"
        );
        Ok(true)
    }

    pub(super) fn should_hold_native_restore_failure(&self, session_id: &str) -> bool {
        let Some(meta) = self.hub.session_row(session_id) else {
            return false;
        };
        if meta.status != Status::Crashed {
            return false;
        }
        self.hub
            .latest_crash_detail(session_id)
            .as_deref()
            .is_some_and(crate::provider_behavior::is_native_session_restore_timeout)
    }

    pub(super) fn recycle_session_inner(&self, session_id: &str) -> Result<(), String> {
        if let Some(info) = self.hub.session_info(session_id) {
            self.check_p10_runtime_gate(
                &info.meta.provider,
                &info.meta.machine_id,
                crate::admission::P10_CAP_LAUNCH,
            )?;
        }
        let runtime = self.runtime_for_session(session_id)?;
        let session = self.start_session(session_id)?;
        // First of all, as for another release: nothing may take the session for
        // one that nobody starts.
        let reload_fence = runtime.begin_reload_fence(session_id);
        self.hub.set_status(session_id, Status::Starting, None);
        runtime.reset(session);
        reload_fence.disarm();
        Ok(())
    }

    pub(super) fn runtime_for_session(
        &self,
        session_id: &str,
    ) -> Result<Arc<RemoteRuntime>, String> {
        let machine_id = self
            .hub
            .session_machine_id(session_id)
            .ok_or_else(|| format!("unknown session {session_id:?}"))?;
        self.router
            .runtime(&machine_id)
            .ok_or_else(|| format!("machine {machine_id:?} is not connected"))
    }

    /// Controller-engine-private cancellation of an in-flight Automation turn.
    /// Ordinary client callers remain blocked by `start_cancel_turn`.
    pub fn cancel_automation_turn(&self, session_id: &str) -> Result<(), String> {
        if !self.hub.is_automation_run(session_id) {
            return Err("session is not an automation run".into());
        }
        let runtime = self.runtime_for_session(session_id)?;
        if runtime.has_worker(session_id) {
            runtime.cancel(session_id);
        }
        Ok(())
    }

    /// Controller-engine-private hard stop of an Automation run's worker
    /// without deleting the Hub session or transcript. What still waits for
    /// the account or the Machine is withdrawn, so it cannot go out later. A
    /// prompt that is not handed over yet loses its token and is refused. The
    /// lifecycle lock keeps a handover from being between the two.
    pub fn stop_automation_worker(&self, session_id: &str) -> Result<bool, String> {
        if !self.hub.is_automation_run(session_id) {
            return Err("session is not an automation run".into());
        }
        let _lifecycle = self.lifecycle.lock();
        self.hub.clear_automation_dispatch_token(session_id);
        let runtime = self.runtime_for_session(session_id)?;
        let had_worker = runtime.has_worker(session_id);
        runtime.withdraw_unsent(session_id);
        if had_worker {
            runtime.cancel(session_id);
            runtime.stop(session_id);
        }
        Ok(had_worker)
    }

    /// Reconcile and recycle every session rooted in a Columbus project after
    /// its checkout was replaced. This is the migration fence for the case
    /// where the pathname stayed stable but a running worker still owns the old
    /// directory inode. It preserves Matrix and native agent session ids.
    pub fn reconcile_project_sessions(
        &self,
        project: &str,
        dry_run: bool,
    ) -> Result<Vec<String>, String> {
        let _lifecycle = self.lifecycle.lock();
        let columbus = self.workspace_root.join("columbus");
        current_project_checkout(&columbus, project).ok_or_else(|| {
            format!(
                "cannot reconcile Matrix sessions for Columbus project {project:?}: no usable current checkout; run `harness-cli --root {} project path {project}` first",
                columbus.display()
            )
        })?;
        let sessions: Vec<_> = self
            .hub
            .session_list()
            .into_iter()
            .filter(|meta| {
                session_belongs_to_project(&columbus, PathBuf::from(&meta.cwd).as_path(), project)
            })
            .collect();
        let active: Vec<_> = sessions
            .iter()
            .filter(|meta| {
                matches!(meta.status, Status::Busy | Status::Starting)
                    || self.hub.session_has_in_flight_prompt(&meta.id)
            })
            .map(|meta| format!("{} ({:?})", meta.id, meta.status))
            .collect();
        if !active.is_empty() {
            return Err(format!(
                "cannot migrate Columbus project {project:?} while Matrix sessions are active: {}. Wait for those turns to finish and retry the migration",
                active.join(", ")
            ));
        }
        let session_ids: Vec<_> = sessions.into_iter().map(|meta| meta.id).collect();
        if dry_run {
            return Ok(session_ids);
        }

        for session_id in &session_ids {
            self.resolve_and_persist_cwd(session_id)?;
            self.recycle_session_inner(session_id)?;
        }
        Ok(session_ids)
    }
}
