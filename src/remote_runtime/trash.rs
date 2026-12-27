//! Reversible Trash. Only the current connection can act on its worker reports.
use super::{
    CoreCommand, Frame, HashSet, Ordering, RemoteRuntime, Shared, WorkerSnapshot, WorkerState,
    command_unsupported_reason, foreign_session, live_delivery_owner, write_broker_frame,
};
use crate::runtime_wire::DeliveryTarget;

impl RemoteRuntime {
    /// A cold session with abandoned history cannot load its tail. In that
    /// case read the Machine's exit report directly, without projecting it.
    #[must_use]
    pub fn trash_worker_ended(&self, id: &str) -> bool {
        let shared = &self.shared;
        if !self.connected()
            || !shared.inventory_seen.load(Ordering::Acquire)
            || self.has_cleared_worker(id)
            || self.has_pending_prompt(id)
            || shared.optimistic_revivals.lock().contains(id)
            || shared.active_reset_owners.lock().contains_key(id)
            || shared.resetting.lock().contains(id)
            || shared.shutdown.load(Ordering::Acquire)
        {
            return false;
        }
        let current = self.worker_snapshot(id);
        if current
            .as_ref()
            .is_some_and(|w| w.state != WorkerState::Exited)
        {
            return false;
        }
        if self.reports_no_worker(id) {
            return true;
        }
        if !shared.hub.output_is_abandoned(id) || foreign_session(shared, id) {
            return false;
        }
        let pending = shared.pending_inventory.lock().get(id).cloned();
        pending.is_some_and(|(w, _, _)| {
            w.state == WorkerState::Exited
                && !w.worker_epoch.is_empty()
                && current.is_none_or(|old| old.worker_epoch == w.worker_epoch)
                && shared.hub.matches_runtime_agent(id, w.agent_no)
                && shared.hub.matches_runtime_snapshot_binding(&w)
        })
    }

    /// The same admission as a worker reported on reconnect. No command
    /// survives the connection or runs after a successful restore.
    pub fn release_trashed_worker(&self, id: &str) {
        if self.connected() {
            observed(&self.shared, id);
            let _ = self.shared.notify.send(());
        }
    }
}

pub(super) fn observed(shared: &Shared, id: &str) {
    if shared.hub.session_is_trashed(id) {
        shared.trash_reports.lock().insert(id.to_owned());
    }
}

// Step A: use Hub::held_after_restore here when available. Until then
// every delivery hold protects the worker from both actions.
fn held(shared: &Shared, id: &str) -> bool {
    shared.hub.delivery_hold(id).is_some()
        || shared.hub.check_trash_deletion(id).is_err()
        || shared.hub.waits_for_person(id)
}

fn eligible(shared: &Shared, w: &WorkerSnapshot) -> bool {
    let id = &w.session_id;
    let hub = &shared.hub;
    !shared.shutdown.load(Ordering::Acquire)
        && shared.connected.load(Ordering::Acquire)
        && !foreign_session(shared, id)
        && hub.session_row(id).is_some_and(|m| {
            m.trashed_at_ms.is_some()
                && !m.closing
                && (m.execution_binding.is_none()
                    || m.execution_binding
                        .as_ref()
                        .is_some_and(|b| b.is_colocated())
                        && m.require_colocated_admission().is_ok())
        })
        && !held(shared, id)
        && !hub.misses_output(id)
        && !hub.agent_advance_reserved(id)
        && hub.matches_runtime_agent(id, w.agent_no)
        && hub.matches_runtime_snapshot_binding(w)
        && !shared.resetting.lock().contains(id)
        && !shared.pending_worker_events.lock().contains_key(id)
        && !shared.pending_inventory.lock().contains_key(id)
        && !shared
            .pending
            .lock()
            .values()
            .any(|cmd| cmd.session_id() == Some(id.as_str()))
}

#[derive(Default)]
pub(super) struct Sent {
    turns: HashSet<(String, String)>,
    sleeps: HashSet<(String, String)>,
}

impl Sent {
    fn command(&self, shared: &Shared, w: &WorkerSnapshot) -> Option<CoreCommand> {
        if !live_delivery_owner(w) || w.worker_epoch.is_empty() || w.state == WorkerState::Starting
        {
            return None;
        }
        let session_id = w.session_id.clone();
        let key = (session_id.clone(), w.worker_epoch.clone());
        let next = || shared.command_counter.fetch_add(1, Ordering::Relaxed);
        if w.state == WorkerState::Busy
            || w.current_turn_id.is_some()
            || !w.pending_permissions.is_empty()
        {
            // Plain Cancel can wait at the Machine for a future worker.
            let turn_id = w.current_turn_id.clone().filter(|id| !id.is_empty())?;
            if self.turns.contains(&key)
                || self.sleeps.contains(&key)
                || w.delivery_controls.version == 0
            {
                return None;
            }
            let command_id = format!("trash-cancel-{}-{}", std::process::id(), next());
            Some(CoreCommand::CancelTurn {
                session_id,
                target: DeliveryTarget {
                    worker_epoch: w.worker_epoch.clone(),
                    turn_id,
                },
                cmid: command_id.clone(),
                command_id,
            })
        } else if w.state == WorkerState::Running
            && !self.sleeps.contains(&key)
            && shared.hibernation_epoch_supported.load(Ordering::Acquire)
            && !w.has_worker_pins()
            && w.pending_prompt_count == 0
            && !w.native_cycle_active
            && w.native_cycle_id.is_none()
        {
            Some(CoreCommand::HibernateSession {
                session_id,
                command_id: format!("trash-sleep-{}-{}", std::process::id(), next()),
                expected_worker_epoch: Some(w.worker_epoch.clone()),
            })
        } else {
            None
        }
    }

    pub(super) async fn report(
        &mut self,
        shared: &Shared,
        writer: &mut tokio::net::unix::OwnedWriteHalf,
    ) -> anyhow::Result<()> {
        let reports = std::mem::take(&mut *shared.trash_reports.lock());
        for id in reports {
            let Some(w) = shared.workers.lock().get(&id).cloned() else {
                continue;
            };
            let Some(command) = self.command(shared, &w) else {
                continue;
            };
            if !eligible(shared, &w) || command_unsupported_reason(shared, &command).is_some() {
                continue;
            }
            let key = (id.clone(), w.worker_epoch.clone());
            if shared.unresolved_highwater_floors.lock().contains_key(&key) {
                continue;
            }
            if shared.hub.output_is_in_ledger(&id) {
                if shared.hub.durable_output(&id, &w.worker_epoch) < w.last_runtime_seq {
                    continue;
                }
            } else if w.last_runtime_seq > 0 || shared.hub.has_store_writer() {
                if shared.highwaters.lock().get(&key).unwrap_or_default() < w.last_runtime_seq {
                    continue;
                }
                let Some(barrier) = shared.hub.session_store_barrier(&id) else {
                    continue;
                };
                if !matches!(
                    tokio::time::timeout(std::time::Duration::from_secs(2), barrier).await,
                    Ok(Ok(Ok(true)))
                ) {
                    continue;
                }
            }
            // Restore checks this fence while holding the session rows. Take
            // it only after persistence, and keep it through the socket write.
            let Ok(_guard) = shared.hub.begin_folder_tx() else {
                continue;
            };
            if !eligible(shared, &w) || shared.workers.lock().get(&id) != Some(&w) {
                continue;
            }
            if matches!(command, CoreCommand::CancelTurn { .. }) {
                self.turns.insert(key);
            } else {
                self.sleeps.insert(key);
            }
            write_broker_frame(writer, &Frame::CoreCommand { command }).await?;
        }
        Ok(())
    }
}
