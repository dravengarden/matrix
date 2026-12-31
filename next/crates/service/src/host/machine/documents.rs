//! One bounded outstanding batch on the selected authenticated line.
//! Disconnect drops its sender. A lost reply never causes a second dispatch.
use super::super::blocks::portable::Place;
use super::*;
use machine_wire::MachineEvent;
use sha2::{Digest, Sha256};
pub(super) struct Pending {
    id: String,
    answer: oneshot::Sender<MachineEvent>,
    throttled: Box<dyn FnOnce() + Send>,
}
pub(super) fn answered(pending: &mut Option<Pending>, event: &MachineEvent) -> bool {
    let MachineEvent::PluginHostResponse { request_id, .. } = event else {
        return false;
    };
    if let Some(p) = pending.take_if(|p| p.id == *request_id) {
        // Count a confirmed limit even if the page has stopped waiting.
        if matches!(event, MachineEvent::PluginHostResponse {
            accepted:false, started:true, detail:Some(detail), ..
        } if detail == "portable_usage_throttled")
        {
            (p.throttled)();
        }
        let _ = p.answer.send(event.clone());
        true
    } else {
        false
    }
}
fn line(state: &Presence) -> Option<(Connection, String)> {
    let id = state.active.filter(|_| state.away.is_none())?;
    let key = state.recipient.as_ref()?;
    Some((id, format!("{:x}", Sha256::digest(key))))
}
impl Machines {
    pub(in crate::host) fn translation_line(&self, machine: &str) -> Option<(Connection, String)> {
        line(&self.peers.get(machine)?.presence.lock().unwrap())
    }
    pub(in crate::host) fn translate(
        &self,
        p: &Place,
        id: &str,
        throttled: impl FnOnce() + Send + 'static,
        write: impl FnOnce(&Link<Adapter>, Connection) -> Result<Result<(), Error>, &'static str>,
    ) -> Result<oneshot::Receiver<MachineEvent>, &'static str> {
        let peer = self
            .peers
            .get(&p.machine)
            .ok_or("portable_usage_machine_unavailable")?;
        let mut state = peer.presence.lock().unwrap();
        let (conn, recipient) = line(&state).ok_or("portable_usage_machine_unavailable")?;
        if Some(conn) != p.connection || recipient != p.enrolment {
            return Err("machine_connection_changed");
        }
        if *self.stop.borrow() || self.db.needs_review() {
            return Err("account_unavailable");
        }
        if state
            .translation
            .as_ref()
            .is_some_and(|p| !p.answer.is_closed())
        {
            return Err("account_busy");
        }
        let (answer, rx) = oneshot::channel();
        match write(&peer.link, conn)? {
            Ok(()) => {
                state.translation = Some(Pending {
                    id: id.into(),
                    answer,
                    throttled: Box::new(throttled),
                })
            }
            Err(Error::Stale) => return Err("machine_connection_changed"),
            Err(Error::Busy) => return Err("account_busy"),
            Err(Error::Conflict) => return Err("account_blocked"),
            // Drop the sender: the transport cannot prove non-admission.
            Err(_) => drop(answer),
        }
        Ok(rx)
    }
}
