//! Async driver admission under the synchronous lifecycle lock.
use super::{Status, Supervisor};

impl crate::remote_runtime::session_agent_advance::AgentAdvanceAdmission for Supervisor {
    fn reserve_session_agent_advance(
        &self,
        session: &str,
        op: &str,
    ) -> Result<crate::model::SessionMeta, String> {
        let _lifecycle = self.lifecycle.lock();
        if !self.is_dormant_locked(session, None) {
            return Err("session is not dormant for agent advance".into());
        }
        if let Ok(runtime) = self.runtime_for_session(session)
            && runtime.worker_snapshot(session).is_some_and(|worker| {
                worker.uncertain_effect.is_some()
                    || worker.current_turn_id.is_some()
                    || worker.pending_prompt_count != 0
            })
        {
            return Err("session has unsettled runtime effects".into());
        }
        self.hub.reserve_agent_advance(session, op)?;
        self.hub
            .session_info(session)
            .map(|info| info.meta)
            .ok_or_else(|| "session unavailable".into())
    }
}

impl Supervisor {
    pub(super) fn validate_recovery_agent(
        &self,
        session: &str,
        key: &crate::session_agent_key::SessionAgentKey,
    ) -> Result<(), String> {
        if key.session_id() != session
            || self.hub.agent_advance_reserved(session)
            || self
                .hub
                .session_info(session)
                .is_none_or(|info| info.meta.active_agent_no != key.agent_no())
        {
            return Err("execution recovery agent changed before worker replacement".into());
        }
        Ok(())
    }
}

/// A recovered binding may outlive its initiating agent. Retain the producing
/// identity through the delayed worker replacement, not just the binding.
#[derive(Clone)]
pub struct RecoveryHandoff {
    pub key: crate::session_agent_key::SessionAgentKey,
    pub intent: crate::execution_environment::RecoveryV1,
}

impl Supervisor {
    pub fn recover_execution_handoff(
        &self,
        session_id: &str,
        handoff: RecoveryHandoff,
    ) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock();
        self.validate_recovery_agent(session_id, &handoff.key)?;
        self.recover_execution_admitted(session_id, handoff.intent)
    }

    /// As [`Self::recover_execution_handoff`], for a session that waits for
    /// nothing. Every prompt goes to its worker under the same lock, so none can
    /// leave between the question and the replacement. `None`: it is not `idle`.
    pub fn recover_idle_execution(
        &self,
        session_id: &str,
        handoff: RecoveryHandoff,
        idle: impl FnOnce() -> bool,
    ) -> Option<Result<(), String>> {
        let _lifecycle = self.lifecycle.lock();
        idle().then(|| {
            self.validate_recovery_agent(session_id, &handoff.key)?;
            self.recover_execution_admitted(session_id, handoff.intent)
        })
    }

    pub fn recover_execution_session(
        &self,
        session_id: &str,
        intent: crate::execution_environment::RecoveryV1,
    ) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock();
        self.recover_execution_admitted(session_id, intent)
    }

    fn recover_execution_admitted(
        &self,
        session_id: &str,
        intent: crate::execution_environment::RecoveryV1,
    ) -> Result<(), String> {
        let _admission = self
            .recovery_admission
            .lock()
            .clone()
            .map(|admit| admit(session_id))
            .transpose()?;
        self.recover_execution_session_inner(session_id, intent)
    }

    pub(super) fn recover_execution_session_inner(
        &self,
        session_id: &str,
        intent: crate::execution_environment::RecoveryV1,
    ) -> Result<(), String> {
        if self.hub.agent_advance_reserved(session_id) {
            return Err("session agent advance is pending".into());
        }
        let runtime = self.runtime_for_session(session_id)?;
        let session = self.start_session(session_id)?;
        if !session
            .execution_binding
            .as_ref()
            .and_then(|b| b.decode().ok())
            .is_some_and(|b| intent.accepts(&b))
        {
            return Err("execution recovery binding changed before worker replacement".into());
        }
        self.hub.set_status(session_id, Status::Starting, None);
        let binding = session
            .execution_binding
            .as_ref()
            .and_then(|b| b.decode().ok())
            .ok_or("missing execution binding")?;
        if runtime.worker_matches_execution(session_id, &binding) {
            runtime.retry_execution_recovery(session)?;
        } else {
            runtime.recover_execution(session, intent)?;
        }
        Ok(())
    }
}
