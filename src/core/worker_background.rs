use super::rule_inputs::{rule_now, rule_status};
use super::{Hub, Outbound, Session, Status};
use crate::matrix_session_rules::{Rules, Status as RuleStatus, background, settled};
use crate::runtime_wire::{WorkerSnapshot, WorkerState};

pub(super) type WorkerBackground = background::State;

fn decide(state: &mut WorkerBackground, command: background::Command) {
    *state = settled(background::Background::decide(state, command, rule_now())).state;
}

fn snapshot_command(worker: &WorkerSnapshot) -> background::Command {
    background::Command::Snapshot {
        connected: worker.has_connected_owner(),
        status: match worker.state {
            WorkerState::Starting => RuleStatus::Starting,
            WorkerState::Running | WorkerState::Draining => RuleStatus::Running,
            WorkerState::Busy => RuleStatus::Busy,
            WorkerState::Exited => RuleStatus::Exited,
            WorkerState::Crashed => RuleStatus::Crashed,
        },
        level: worker.background_tasks,
        reports_pins: worker.reports_worker_pins,
        pins: worker.effective_worker_pins(worker.reports_worker_pins),
    }
}

pub(super) fn restored(
    worker: Option<&WorkerSnapshot>,
    meta: &mut super::SessionMeta,
) -> WorkerBackground {
    let mut background = WorkerBackground::default();
    if let Some(worker) = worker {
        decide(&mut background, snapshot_command(worker));
    }
    meta.background_tasks = background.count();
    meta.passive_background_tasks = background.passive();
    meta.worker_pinned = background.pinned();
    background
}

impl Session {
    pub(super) fn reset_worker_background(&mut self, exited: bool) -> bool {
        let reset = background::Command::Reset { exited };
        decide(&mut self.worker_background, reset);
        self.refresh_background_state()
    }

    pub(super) fn set_live_worker(&mut self, live: bool) {
        let command = background::Command::Live { live };
        decide(&mut self.worker_background, command);
    }

    pub(super) fn sync_worker_background_for_status(&mut self, status: Status) -> bool {
        let to = rule_status(status);
        if !WorkerBackground::follows(to) {
            return false;
        }
        let changed = background::Command::StatusChanged { to };
        decide(&mut self.worker_background, changed);
        self.refresh_background_state()
    }

    pub(super) fn refresh_background_state(&mut self) -> bool {
        let count = self.worker_background.count();
        let passive = self.worker_background.passive();
        let pinned = self.worker_background.pinned();
        let count_changed = std::mem::replace(&mut self.meta.background_tasks, count) != count;
        let passive_changed =
            std::mem::replace(&mut self.meta.passive_background_tasks, passive) != passive;
        let pinned_changed = std::mem::replace(&mut self.meta.worker_pinned, pinned) != pinned;
        count_changed || passive_changed || pinned_changed
    }
}

impl Hub {
    /// Pin evidence for the exact worker currently projected by the Hub. While
    /// its output is not taken, what the worker does is unknown, so whatever
    /// looks for an idle one passes it by.
    #[must_use]
    pub fn worker_pins(&self, session_id: &str) -> Option<u32> {
        if self.output_is_behind(session_id) {
            return None;
        }
        self.inner
            .sessions
            .lock()
            .get(session_id)?
            .worker_background
            .pins()
    }

    /// The level from a retained worker may include entities represented in the
    /// task ledger; count only the part that the rows have not described.
    #[must_use]
    pub fn worker_background_level(&self, session_id: &str) -> u32 {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .and_then(|session| session.worker_background.level)
            .unwrap_or_default()
    }

    pub fn set_background_tasks(&self, session_id: &str, count: u32) {
        self.observe_worker_background_level(session_id, count, None);
    }

    pub fn observe_worker_background_level(
        &self,
        session_id: &str,
        count: u32,
        reported_pins: Option<Option<u32>>,
    ) {
        let pins = reported_pins.flatten();
        self.mutate_background(session_id, background::Command::Level { count, pins });
    }

    pub fn observe_worker_background_snapshot(&self, snapshot: &WorkerSnapshot) {
        self.mutate_background(&snapshot.session_id, snapshot_command(snapshot));
    }

    #[must_use]
    pub fn task_watermark(&self, session_id: &str) -> u64 {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .map_or(0, |session| session.worker_background.watermark)
    }

    pub fn project_unified_background_tasks(
        &self,
        session_id: &str,
        rows: u32,
        worker_rows: u32,
        passive_rows: u32,
        changed: bool,
    ) {
        let (watermark, meta_changed) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return;
            };
            let rows = background::Rows {
                all: rows,
                of_worker: worker_rows,
                passive: passive_rows,
            };
            let counted = background::Command::Rows { rows, changed };
            decide(&mut session.worker_background, counted);
            let watermark = session.worker_background.watermark;
            (watermark, session.refresh_background_state())
        };
        if meta_changed {
            self.broadcast_session(session_id);
        }
        if changed {
            self.fanout(Outbound::SessionTasksUpdated {
                session_id: session_id.to_owned(),
                controller_boot_epoch: self.boot_epoch().to_owned(),
                controller_watermark_seq: watermark,
            });
        }
    }

    pub fn task_output_available(
        &self,
        session: String,
        task_id: String,
        total_bytes: u64,
        output_evicted: bool,
    ) {
        self.fanout(Outbound::SessionTaskOutputAvailable {
            session_id: session,
            task_id,
            total_bytes,
            output_evicted,
        });
    }

    fn mutate_background(&self, session_id: &str, command: background::Command) {
        let changed = self
            .inner
            .sessions
            .lock()
            .get_mut(session_id)
            .is_some_and(|session| {
                decide(&mut session.worker_background, command);
                session.refresh_background_state()
            });
        if changed {
            self.broadcast_session(session_id);
        }
    }
}

pub(super) fn restore_native_thread(
    meta: &mut super::SessionMeta,
    worker: Option<&WorkerSnapshot>,
) {
    if let Some(id) = worker.and_then(|worker| worker.agent_session_id.as_ref()) {
        meta.agent_session_id = Some(id.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::super::runtime_reconciliation_tests::{restored_busy, worker_snapshot};
    use super::*;

    #[test]
    fn restored_worker_background_does_not_assume_passive_rows() {
        let mut meta = restored_busy("s1").meta;
        let mut snapshot = worker_snapshot("s1", "epoch");
        snapshot.background_tasks = Some(2);
        meta.background_tasks = 2;
        meta.passive_background_tasks = 1;

        let background = restored(Some(&snapshot), &mut meta);
        assert_eq!(meta.background_tasks, 2);
        assert_eq!(meta.passive_background_tasks, 0);
        assert_eq!(background.passive(), 0);
    }
}
