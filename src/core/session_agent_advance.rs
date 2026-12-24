//! Session-local advance reservation and installation of the store's already
//! committed marker. No user entry point initiates this reservation in S1.
use super::rule_inputs::{rule_now, rule_status};
use super::*;
use crate::matrix_session_rules::advance::{Advance, Command, Refusal, Standing, State};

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

    /// Called under Supervisor's synchronous lifecycle lock; the reservation,
    /// not that lock, survives the subsequent store and Machine awaits.
    pub fn reserve_agent_advance(&self, session: &str, op: &str) -> Result<(), String> {
        let _projection = self.runtime_projection_exclusive();
        if self.is_actor_session(session) {
            // Its last commit would write settings that the actor has.
            return Err(ACTOR_REFUSAL.into());
        }
        let sessions = self.inner.sessions.lock();
        let state = sessions.get(session).ok_or("session unavailable")?;
        let waits = self.waiting(state);
        let standing = Standing {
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

    /// Startup loads the complete nonterminal set before admitting ingress.
    /// Recovery must retain this fence even if the old runtime looks active.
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

    /// The installed startup fence also retains locally committed but not yet
    /// projected operations, so a failed projection read is retried.
    pub fn reserved_agent_advances(&self) -> Vec<(String, String)> {
        self.inner
            .agent_advance_reservations
            .lock()
            .0
            .iter()
            .filter_map(|(session, held)| Some((session.clone(), held.operation.clone()?)))
            .collect()
    }

    pub fn release_agent_advance(&self, session: &str, op: &str) {
        let operation = op.to_owned();
        let mut reservations = self.inner.agent_advance_reservations.lock();
        let _released = reservations.settle(session, Command::Release { operation });
    }

    pub fn apply_committed_agent_advance(
        &self,
        from: u32,
        row: crate::store::RestoreIndexRow,
        marker: Envelope,
    ) -> anyhow::Result<()> {
        let session = row.meta.id.clone();
        let guard = self.runtime_projection_exclusive();
        {
            let mut sessions = self.inner.sessions.lock();
            let current = sessions
                .get_mut(&session)
                .ok_or_else(|| anyhow::anyhow!("session unavailable"))?;
            if current.meta.active_agent_no == row.meta.active_agent_no {
                return Ok(());
            }
            anyhow::ensure!(
                current.meta.active_agent_no == from
                    && marker.session_id == session
                    && marker.seq >= current.next_seq,
                "Hub advance projection changed"
            );
            current.meta.active_agent_no = row.meta.active_agent_no;
            current.meta.agent_count = row.meta.agent_count;
            current.meta.provider = row.meta.provider;
            current.meta.provider_account_id = row.meta.provider_account_id;
            current.meta.provider_version = row.meta.provider_version;
            current.meta.provider_generation_digest = row.meta.provider_generation_digest;
            current.meta.provider_auth_generation = row.meta.provider_auth_generation;
            current.meta.provider_behavior = row.meta.provider_behavior;
            current.meta.execution_binding = row.meta.execution_binding;
            current.meta.agent_session_id = row.meta.agent_session_id;
            current.config_preferences = row.config_preferences;
            // An advance is not a Clear: preserve every old event and native
            // root, but fence the old runtime context before the next launch.
            current.runtime_epochs.advance();
            current.next_seq = row.next_seq;
            if let Some(boundary) = context_rollover::HistoryBoundary::from_event(&marker.event) {
                current.history_boundary = boundary;
            }
            if let Event::Update { update } = &marker.event {
                current.restored_context_has_user_message =
                    Some(crate::context_rollover::resumes_native(update));
            }
            if let Some(canonical) = self.inner.history_reducer.lock().reduce(marker.clone()) {
                Self::apply_canonical_hot_log(current, marker.seq, canonical);
            }
            current.last_activity = std::time::Instant::now();
        }
        drop(guard);
        self.finish_pushed_event(&session, marker, true, false);
        Ok(())
    }
}
