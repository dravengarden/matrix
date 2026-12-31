use super::*;
use machine_wire::{CoreCommand, TerminalTarget, WorkerState};

impl<L: Ledger> Inner<L> {
    fn current(&self, session: &str) -> Result<&WorkerSnapshot, Error> {
        let w = self.workers.get(session).ok_or(Error::Stale)?;
        let view = self.ledger.view(session)?.ok_or(Error::Stale)?;
        if self.phase != Phase::Online
            || !view.accepts(w)
            || view.cursor() != w.last_runtime_seq
            || !matches!(w.state, WorkerState::Running | WorkerState::Busy)
            || w.drain_requested
            || view.worker_fault
            || view.unreachable
            || view.exited
            || view.crashed
            || view.held
            || view.uncertain_effect
        {
            return Err(Error::Stale);
        }
        Ok(w)
    }
}
impl<L: Ledger> Link<L> {
    pub fn activity_worker(&self, session: &str) -> Result<WorkerSnapshot, Error> {
        self.with(|i| Ok(i.current(session)?.clone()))
    }
    /// The caller has resolved the target from the worker's own complete report.
    /// Never enqueue a stop behind a write or carry it over a reconnect.
    pub fn stop_reported(
        &self,
        session: &str,
        worker: &WorkerSnapshot,
        id: String,
        task: String,
        terminal: Option<TerminalTarget>,
    ) -> Result<(), Error> {
        self.with(|i| {
            let w = i.current(session)?;
            if i.pending.is_some()
                || w.worker_epoch != worker.worker_epoch
                || w.last_runtime_seq != worker.last_runtime_seq
            {
                return Err(Error::Stale);
            }
            let command = match terminal {
                Some(target) if target.worker_epoch == w.worker_epoch => {
                    CoreCommand::CancelAcpTerminal {
                        session_id: session.into(),
                        command_id: id,
                        target,
                    }
                }
                None if w.supports_subagent_cancel => CoreCommand::CancelSubagent {
                    session_id: session.into(),
                    command_id: id,
                    subagent_session_id: task,
                },
                _ => return Err(Error::Stale),
            };
            i.send(wire::runtime(Frame::CoreCommand { command }))
        })
    }
}
