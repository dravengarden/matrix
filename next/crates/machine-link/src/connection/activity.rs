use super::*;
use machine_wire::{CoreCommand, TerminalTarget, WorkerState};

impl<L: Ledger> Inner<L> {
    fn current(&self, session: &str) -> Result<&WorkerSnapshot, Error> {
        let w = self.workers.get(session).ok_or(Error::Stale)?;
        let view = self.ledger.view(session)?.ok_or(Error::Stale)?;
        if self.phase != Phase::Online
            || !view.accepts(w)
            || view.cursor() != w.last_runtime_seq
            || !(matches!(w.state, WorkerState::Running | WorkerState::Busy)
                || w.state == WorkerState::Draining && wire::stays(w))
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
    /// Only complete, authenticated snapshots whose replay reached the ledger.
    pub fn rolling_workers(&self) -> Result<Vec<WorkerSnapshot>, Error> {
        self.with(|i| {
            if i.phase != Phase::Online
                || i.pending.is_some()
                || !i.starting.is_empty()
                || !i.starts.is_empty()
                || !i.controls.is_empty()
            {
                return Err(Error::Busy);
            }
            i.workers.keys().map(|s| i.current(s).cloned()).collect()
        })
    }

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
                // Its Machine takes this from no worker that it replaces.
                Some(target) if target.worker_epoch == w.worker_epoch && !w.drain_requested => {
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

/// Only the latest in-flight panel of a worker, lost with the line.
/// A durable terminal receipt remains authoritative.
#[derive(Default)]
pub(super) struct Panel {
    worker: String,
    id: String,
    text: String,
    cancelled: bool,
    synthetic: bool,
    status: Option<String>,
}
impl Panel {
    pub(super) fn observe(&mut self, worker: &str, id: &str, event: &machine_wire::SideEvent) {
        use machine_wire::SideEvent::*;
        if self.worker != worker || self.id != id {
            *self = Self {
                worker: worker.into(),
                id: id.into(),
                ..Default::default()
            };
        }
        match event {
            Delta { text } if self.text.len() + text.len() <= 262144 => self.text.push_str(text),
            Status { status } if status.len() <= 512 => self.status = Some(status.clone()),
            Cancelled => {
                self.cancelled = true;
                self.text.clear()
            }
            Completed { synthetic, .. } => {
                self.synthetic = *synthetic;
                self.text.clear()
            }
            Error { .. } => self.text.clear(),
            _ => {}
        }
    }
}
pub struct SideProgress {
    pub text: String,
    pub cancelled: bool,
    pub synthetic: bool,
    pub status: Option<String>,
}
impl<L: Ledger> Link<L> {
    pub fn side_progress(&self, s: &str, worker: &str, id: &str) -> Option<SideProgress> {
        self.with(|i| {
            let p = i
                .panels
                .get(s)
                .filter(|p| p.worker == worker && p.id == id)
                .ok_or(Error::Stale)?;
            Ok(SideProgress {
                text: p.text.clone(),
                cancelled: p.cancelled,
                synthetic: p.synthetic,
                status: p.status.clone(),
            })
        })
        .ok()
    }
    pub fn stop_side(&self, s: &str, worker: &str, id: &str, discard: bool) -> Result<(), Error> {
        self.with(|i| {
            let w = i.current(s)?;
            if i.pending.is_some()
                || w.worker_epoch != worker
                || w.drain_requested
                || !id.starts_with("aside:")
                || !w
                    .btw
                    .as_ref()
                    .is_some_and(|b| b.supported && (discard || b.cancel))
            {
                return Err(Error::Stale);
            }
            let command = if discard {
                CoreCommand::BtwDiscard {
                    session_id: s.into(),
                    worker_epoch: worker.into(),
                    command_id: format!("discard:{id}"),
                    conversation_id: id.into(),
                }
            } else {
                CoreCommand::BtwCancel {
                    session_id: s.into(),
                    worker_epoch: worker.into(),
                    command_id: format!("cancel:{id}"),
                    conversation_id: id.into(),
                    request_id: id.into(),
                }
            };
            i.send(wire::runtime(Frame::CoreCommand { command }))
        })
    }
}
