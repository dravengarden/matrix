//! Session-local execution maintenance and legacy reservation fixtures.
use super::rule_inputs::rule_now;
#[cfg(test)]
use super::rule_inputs::rule_status;
use super::*;
use crate::matrix_session_rules::advance::{Advance, Command, Refusal, State};

/// Only sessions that have a reservation.
#[derive(Default)]
pub(super) struct LifecycleReservations(HashMap<String, State>);

impl LifecycleReservations {
    fn settle(&mut self, session: &str, command: Command) -> Result<(), Refusal> {
        let held = self.0.remove(session).unwrap_or_default();
        let decided = Advance::decide(&held, command, rule_now());
        let (next, answer) = match decided {
            Ok(outcome) => (outcome.state, Ok(())),
            Err(refusal) => (held, Err(refusal)),
        };
        if next != State::default() {
            self.0.insert(session.to_owned(), next);
        }
        answer
    }
}

pub struct ExecutionMaintenanceGuard {
    hub: Hub,
    session: String,
}

impl Drop for ExecutionMaintenanceGuard {
    fn drop(&mut self) {
        let mut reservations = self.hub.inner.agent_advance_reservations.lock();
        let _ended = reservations.settle(&self.session, Command::EndMaintenance);
    }
}

impl Hub {
    /// A deletion or recovery owns the same reservation boundary as advance.
    pub fn reserve_execution_maintenance(
        &self,
        session: &str,
    ) -> Result<ExecutionMaintenanceGuard, String> {
        (self.inner.agent_advance_reservations.lock())
            .settle(session, Command::StartMaintenance)
            .map_err(|_taken| "session lifecycle maintenance is in progress")?;
        Ok(ExecutionMaintenanceGuard {
            hub: self.clone(),
            session: session.into(),
        })
    }

    pub fn agent_advance_gate(&self, session: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.inner
            .agent_advance_gates
            .lock()
            .entry(session.into())
            .or_default()
            .clone()
    }

    pub fn agent_advance_reserved(&self, session: &str) -> bool {
        self.inner
            .agent_advance_reservations
            .lock()
            .0
            .get(session)
            .is_some_and(|held| held.operation.is_some())
    }

    /// Whether a move to another agent, or a recovery or deletion of the
    /// execution, has the session. A Clear or a move to the Trash waits.
    pub(super) fn execution_changing(&self, session: &str) -> bool {
        (self.inner.agent_advance_reservations.lock().0)
            .get(session)
            .is_some_and(State::taken)
    }

    #[cfg(test)]
    pub fn reserve_agent_advance(&self, session: &str, op: &str) -> Result<(), String> {
        let _projection = self.runtime_projection_exclusive();
        if self.is_actor_session(session) {
            // Its last commit would write settings that the actor has.
            return Err(ACTOR_REFUSAL.into());
        }
        let sessions = self.inner.sessions.lock();
        let state = sessions.get(session).ok_or("session unavailable")?;
        let waits = self.waiting(state);
        let standing = crate::matrix_session_rules::advance::Standing {
            status: rule_status(state.meta.status),
            prompt: waits.queued > 0
                || waits.in_flight
                || waits.leaving
                || state.delivery_hold.is_some()
                || state.active_turn_id.is_some(),
            unreadable_binding: state
                .meta
                .execution_binding
                .as_ref()
                .is_some_and(|binding| binding.decode().is_err() && binding.colocated().is_none()),
            leaving: state.meta.closing
                || state.clear_pending
                || state.trash_pending
                || state.meta.trashed_at_ms.is_some(),
            in_use: state.lineage_pins > 0 || self.inner.context_edits.lock().contains(session),
        };
        let reserve = Command::Reserve {
            operation: op.to_owned(),
            standing,
        };
        (self.inner.agent_advance_reservations.lock())
            .settle(session, reserve)
            .map_err(|refusal| match refusal {
                Refusal::NotDormant => "session is not dormant for agent advance".to_owned(),
                Refusal::Taken => "another session agent advance is pending".to_owned(),
            })
    }

    #[cfg(test)]
    pub fn restore_agent_advance_reservations(
        &self,
        pending: Vec<(String, String)>,
    ) -> anyhow::Result<()> {
        let mut reservations = self.inner.agent_advance_reservations.lock();
        for (session, operation) in pending {
            let restored = reservations.settle(&session, Command::Restore { operation });
            anyhow::ensure!(restored.is_ok(), "multiple nonterminal advances");
        }
        Ok(())
    }
}
