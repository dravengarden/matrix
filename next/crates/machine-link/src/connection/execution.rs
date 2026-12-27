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
                    rx.recv_timeout(Duration::from_secs(1)),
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
                    && v.binding.worker.as_ref() == Some(&request.worker_epoch)
                    && v.binding.launch.execution_binding.as_deref() == Some(&request.binding)
                    && self
                        .workers
                        .get(session)
                        .is_some_and(|w| wire::live(w) && v.accepts(w))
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
