//! The execution dispatcher never locks a second link. A bounded wakeup
//! signals the target writer, which drains only its own authenticated generation.
use super::*;
use machine_wire::execution::{
    Frame as Packet, Refusal, Response, Runtime,
    protocol::{RuntimeReply, Scope},
};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::time::Duration;

#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    pub machine: String,
    pub generation: u64,
}

pub trait Execution: Send + Sync {
    fn code_only(&self, machine: &str) -> bool;
    fn online(&self, line: Line, wake: SyncSender<()>) -> Result<(), Error>;
    fn offline(&self, line: &Line);
    fn accept(&self, line: &Line, frame: Packet) -> Result<(), Error>;
    /// `Error::Busy` from `send` means the line is behind: keep the frame.
    fn flush(
        &self,
        line: &Line,
        send: &mut dyn FnMut(&str) -> Result<(), Error>,
    ) -> Result<(), Error>;
    fn worker(&self, line: &Line, view: &crate::View) -> Result<(), Error>;
    /// Serialize the first worker byte with route revocation, without waiting
    /// for a journal write while the account authority is held.
    fn first_byte(&self, session: &str, start: bool, write: &mut dyn FnMut()) -> Result<(), Error>;
    fn allowed(&self, session: &str, start: bool) -> bool;
    /// The newest effect of an earlier worker that a person looked at. Its
    /// record stays in the session and every later worker reports it again.
    fn reviewed(&self, session: &str, worker: &str) -> Option<u64>;
}

impl<L: Ledger> Link<L> {
    pub(super) fn arm_execution(&self, i: &mut Inner<L>) -> Result<(), Error>
    where
        L: 'static,
    {
        if i.execution_wake.is_some() || i.ledger.execution().is_none() {
            return Ok(());
        }
        let weak = Arc::downgrade(&self.0);
        let (tx, rx) = sync_channel(1);
        std::thread::Builder::new()
            .name("execution-writer".into())
            .spawn(move || {
                while !matches!(
                    clock::recv_timeout(&rx, Duration::from_secs(1)),
                    Err(RecvTimeoutError::Disconnected)
                ) {
                    let Some(link) = weak.upgrade() else { break };
                    let _ = link.with(|i| i.flush_execution());
                }
            })
            .map_err(|_| Error::Closed)?;
        i.execution_wake = Some(tx);
        Ok(())
    }
}

/// Drop an uncertain effect that a person acknowledged with an earlier End.
pub(super) fn forget_reviewed(ledger: &impl Ledger, w: &mut WorkerSnapshot) {
    if let Some(effect) = &w.uncertain_effect
        && let Some(router) = ledger.execution()
        && router
            .reviewed(&w.session_id, &w.worker_epoch)
            .is_some_and(|n| n >= effect.sequence.max(1))
    {
        w.uncertain_effect = None;
    }
}

impl<L: Ledger> Inner<L> {
    pub(super) fn line(&self) -> Line {
        Line {
            machine: self.machine.clone(),
            generation: self.connection.0,
        }
    }
    pub(super) fn flush_execution(&mut self) -> Result<(), Error> {
        if self.phase != Phase::Online || self.pending.is_some() {
            return Ok(());
        }
        let Some(router) = self.ledger.execution() else {
            return Ok(());
        };
        let line = self.line();
        let socket = self.socket.as_mut().ok_or(Error::Closed)?;
        let result = router.flush(&line, &mut |text| socket.control(text));
        if result.is_err() {
            self.close()?;
        }
        result
    }
    // A worker event can beat the launch snapshot. Bind only the relay,
    // leaving transcript replay, readiness and account evidence to the normal
    // snapshot path. Require the start written on this authenticated line.
    pub(super) fn execution_event(
        &self,
        id: &str,
        agent: Option<u32>,
        epoch: &str,
        event: &machine_wire::RuntimeEvent,
    ) -> Result<(), Error> {
        let Some(router) = self.ledger.execution() else {
            return Ok(());
        };
        let Some(sent) = self.starts.get(id) else {
            return Ok(());
        };
        let Some(mut view) = self.ledger.view(id)? else {
            return Ok(());
        };
        if view.binding.worker.is_some()
            || view.binding.launch.split_binding().is_none()
            || view.binding.launch.agent_no != agent
            || view.exited
            || view.unreachable
            || view.held
            || view.worker_fault
            || view.previous_worker.as_deref() == Some(epoch)
            || epoch.is_empty()
            || epoch.len() > 256
            || epoch == format!("broker-{id}")
            || matches!(
                event,
                machine_wire::RuntimeEvent::Unknown { .. }
                    | machine_wire::RuntimeEvent::Status {
                        state: machine_wire::WorkerState::Exited
                            | machine_wire::WorkerState::Crashed
                            | machine_wire::WorkerState::Draining,
                        ..
                    }
            )
        {
            return Ok(());
        }
        if self.ledger.start_for(&view.binding)?.is_some_and(|r| {
            r.request.attempt.attempt_id == sent.attempt
                && !r.reviewed
                && !matches!(r.outcome, Outcome::NotWritten(_))
        }) {
            view.binding.worker = Some(epoch.into());
            router.worker(&self.line(), &view)?;
        }
        Ok(())
    }
    pub(super) fn execution_frame(&mut self, text: &str) -> Result<(), Error> {
        let packet = match Packet::decode(machine_wire::FromPeer::Machine, text) {
            Ok(frame) => frame,
            Err(_) => {
                self.ledger.keep(text)?;
                if let Some(reply) = Packet::refusal(text) {
                    return self.write(&reply.encode().map_err(|_| Error::Protocol)?);
                }
                return Err(Error::UnknownFrame);
            }
        };
        if self.gateway_ack(&packet) {
            return Ok(());
        }
        // The service asked for it itself and reads the same frame.
        if let Packet::Event {
            event: machine_wire::execution::Event::ExecutionResponse { request_id, .. },
        } = &packet
            && request_id.starts_with(crate::CLEANUP_PREFIX)
        {
            return Ok(());
        }
        let router = self.ledger.execution();
        if let Packet::Runtime {
            frame: Runtime::ExecutionRequest { request },
        } = &packet
        {
            let session = &request.session_id;
            let owner = self.ledger.view(session)?;
            let valid = owner.as_ref().is_some_and(|v| {
                !v.exited
                    && !v.unreachable
                    && !v.worker_fault
                    && !v.held
                    && v.previous_worker.as_ref() != Some(&request.worker_epoch)
                    && v.binding.launch.split_binding() == Some(&request.binding)
                    && match &v.binding.worker {
                        // The relay knows whether an authenticated event already
                        // established an epoch. A request alone cannot do so.
                        None => true,
                        Some(epoch) => {
                            epoch == &request.worker_epoch
                                && self
                                    .workers
                                    .get(session)
                                    .is_some_and(|w| wire::live(w) && v.accepts(w))
                        }
                    }
            });
            if !valid || router.is_none() {
                let reply = RuntimeReply {
                    session_id: session.clone(),
                    worker_epoch: request.worker_epoch.clone(),
                    request_id: request.request_id.clone(),
                    scope: Scope::from_binding(&request.binding),
                    response: Response::Refused {
                        reason: Refusal::IdentityMismatch,
                    },
                };
                let reply = Packet::Runtime {
                    frame: Runtime::ExecutionReply {
                        reply: Box::new(reply),
                    },
                };
                return self.write(&reply.encode().map_err(|_| Error::Protocol)?);
            }
        }
        if let Some(router) = router {
            return router.accept(&self.line(), packet);
        }
        self.ledger.keep(text)
    }
}

// Machine events with new tags are retained by the generic decoder, whereas
// runtime extensions arrive as shape errors. Handle both before the fallback.
pub(super) fn routes(frame: &Result<MachineFrame, machine_wire::Rejected<'_>>, text: &str) -> bool {
    match frame {
        Ok(MachineFrame::Event {
            event: machine_wire::MachineEvent::Unknown { kind, .. },
        }) => kind == "execution_response",
        Err(_) => Packet::is_execution(text),
        _ => false,
    }
}

#[test]
fn retained_reply_reaches_the_relay() {
    let raw = r#"{"type":"event","event":{"event":"execution_response","request_id":"a","response":{"kind":"closed"}}}"#;
    let decoded = machine_wire::decode_from(machine_wire::FromPeer::Machine, raw);
    assert!(decoded.is_ok());
    assert!(routes(&decoded, raw));
    let other = raw.replace("execution_response", "other");
    assert!(!routes(
        &machine_wire::decode_from(machine_wire::FromPeer::Machine, &other),
        &other
    ));
}
