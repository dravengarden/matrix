//! Worker evidence for reversible Trash. An offline Machine is not an empty Machine.
use super::{AppState, HashSet};
use crate::core::SessionMeta;
use crate::runtime_wire::WorkerState;

#[derive(Default)]
pub(crate) struct Removed(HashSet<String>);

impl Removed {
    pub(crate) async fn for_command(
        state: &AppState,
        caller: &super::RequestCaller,
        cmd: &crate::core::Inbound,
    ) -> Self {
        use crate::core::Inbound;
        if caller.is_person()
            && matches!(
                cmd,
                Inbound::DeleteSession { .. } | Inbound::PurgeItems { .. }
            )
        {
            Self::for_person(state).await
        } else {
            Self::default()
        }
    }

    pub(crate) async fn for_person(state: &AppState) -> Self {
        let Some(store) = &state.store else {
            return Self::default();
        };
        let rows = store.list_machines().await.unwrap_or_default();
        Self(
            rows.into_iter()
                .filter(|row| row.revoked)
                .map(|row| row.id)
                .collect(),
        )
    }

    pub(super) fn check(&self, state: &AppState, meta: &SessionMeta) -> Result<(), String> {
        if meta.trashed_at_ms.is_none()
            || meta
                .execution_binding
                .as_ref()
                .is_some_and(|b| !b.is_colocated() || meta.require_colocated_admission().is_err())
        {
            return Ok(());
        }
        let id = &meta.id;
        let machine = &meta.machine_id;
        let runtime = state.runtime_router.runtime(machine);
        // Delivery holds on the queue are resolved by the actor return.
        // Only a backup restore makes the Trash decision itself suspect.
        if state
            .hub
            .delivery_hold(id)
            .is_some_and(|hold| hold.starts_with("restore:"))
            || (state.hub.misses_output(id) && !state.hub.output_is_abandoned(id))
        {
            return Err(
                "The session is on hold or still has unsaved output. Keep it in Trash.".into(),
            );
        }
        let Some(runtime) = runtime.filter(|r| r.connected()) else {
            if self.0.contains(machine) {
                return Ok(());
            }
            return Err(
                "The Machine is offline and has not confirmed that the worker ended.".into(),
            );
        };
        let worker = runtime.worker_snapshot(id);
        if runtime.trash_worker_ended(id) {
            return Ok(());
        }
        let reason = match worker {
            Some(w) if !w.pending_permissions.is_empty() => {
                "The worker is still waiting for permission."
            }
            Some(w) if w.state == WorkerState::Busy || w.current_turn_id.is_some() => {
                "The worker is still running a turn."
            }
            Some(w) if w.has_worker_pins() => {
                "The worker has background work or has not reported its task state."
            }
            Some(w) if w.state == WorkerState::Running => "The worker is still running.",
            Some(w) if w.state == WorkerState::Exited => {
                "The worker exited but its work has not settled."
            }
            None => "The Machine has not finished reporting this session.",
            _ => "The Machine has not confirmed that the worker ended.",
        };
        Err(format!("{reason} Keep the session in Trash."))
    }

    pub(crate) fn batch(&self, state: &AppState, id: &str) -> Result<(), String> {
        if let Some(row) = state.hub.session_row(id) {
            self.check(state, &row)?;
            for member in state.hub.trashed_cascade_members(id) {
                self.check(state, &member)?;
            }
        }
        Ok(())
    }
}
