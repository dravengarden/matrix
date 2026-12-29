//! What a Machine still has of deleted sessions. It hears of the deletion and
//! then of the checkout, which it removes only if nothing in it is unsaved.
//! Every step can be repeated, so a restart simply begins again.
use super::*;
use crate::join::{Joined, Remains};

use std::time::Instant;

const ANSWER: Duration = Duration::from_secs(60);
const SOON: Duration = Duration::from_secs(300);
const LATER: Duration = Duration::from_secs(6 * 3600);
const TOGETHER: usize = 4;

enum Step {
    /// The Machine was told, or asked for the checkout, under this ID.
    Asked(String, Instant, Connection, bool),
    /// It knows, and the checkout can be asked for.
    Told,
    /// It was asked to remove what was there then.
    Wait(Instant),
}
impl Step {
    fn open(&self) -> bool {
        matches!(self, Self::Asked(_, at,..) if at.elapsed() < ANSWER)
    }
}
#[derive(Default)]
pub(super) struct Reclaims {
    owner: Option<(Joined, String)>,
    steps: BTreeMap<String, Step>,
    reasons: BTreeMap<String, String>,
}

fn random() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(format!(
        "{}{:032x}",
        machine_link::CLEANUP_PREFIX,
        u128::from_be_bytes(bytes)
    ))
}

impl Machines {
    pub(in crate::host) fn reclaim(&self, service: &Joined, service_id: &str) -> Result<()> {
        if self.db.needs_review() || *self.stop.borrow() {
            return Ok(());
        }
        let left = service.remains()?;
        {
            let mut work = self.reclaims.lock().unwrap();
            let open = |s: &String| left.iter().any(|r| r.session == *s);
            work.steps.retain(|s, _| open(s));
            work.reasons.retain(|s, _| open(s));
            work.owner = Some((service.clone(), service_id.to_owned()));
        }
        for item in left {
            let Some(peer) = self.peers.get(&item.machine) else {
                continue;
            };
            // The line first, as for every frame that comes in.
            let state = peer.presence.lock().unwrap();
            let Some(conn) = state.active.filter(|_| state.away.is_none()) else {
                continue;
            };
            let mut work = self.reclaims.lock().unwrap();
            if work.steps.values().filter(|s| s.open()).count() >= TOGETHER {
                break;
            }
            let told = match work.steps.get(&item.session) {
                Some(Step::Asked(_, at, line, _)) if *line == conn && at.elapsed() < ANSWER => {
                    continue;
                }
                Some(Step::Told) => true,
                Some(Step::Wait(at)) if *at > Instant::now() => continue,
                _ => false,
            };
            let Some(id) = random() else { continue };
            let sent = if told {
                if item.linked {
                    continue;
                }
                let Some(request) = item.request else {
                    continue;
                };
                peer.link.retire_checkout(conn, id.clone(), request)
            } else {
                peer.link.forget_session(conn, id.clone(), &item.session)
            };
            if sent.is_ok() {
                work.steps
                    .insert(item.session, Step::Asked(id, Instant::now(), conn, told));
            }
        }
        Ok(())
    }

    // Keep filenames out of the ledger and logs. A restart schedules a fresh check.
    pub(in crate::host) fn checkout_status(
        &self,
        service: &Joined,
        subject: &str,
    ) -> Result<Vec<serde_json::Value>> {
        let away = self.away();
        let rows = service.remains()?;
        let work = self.reclaims.lock().unwrap();
        Ok(rows.into_iter().filter(|r|r.tree.is_some() && r.owner.as_deref()==Some(subject)).map(|r|{
            let reason=if r.linked {"A linked copy or another session still needs it."}
            else if !matches!(away.get(&r.machine),Some(None)) {"Machine away. Waiting to check."}
            else if let Some(detail)=work.reasons.get(&r.session){detail}
            else if r.request.is_none() {"The original Machine supplied no checkout identity. Manual inspection required."}
            else {"Waiting for the Machine to confirm removal."};
            serde_json::json!({"session":r.session,"reason":reason})
        }).collect())
    }

    pub(super) fn reclaimed(
        &self,
        peer: &Peer,
        conn: Connection,
        text: &str,
    ) -> Result<bool, Error> {
        if !text.contains(machine_link::CLEANUP_PREFIX) {
            return Ok(false);
        }
        let (id, ack, accepted, payload) = match machine_wire::decode(text) {
            Ok(MachineFrame::Runtime {
                frame:
                    machine_wire::Frame::CommandAck {
                        command_id,
                        session_id,
                        accepted,
                        ..
                    },
            }) => (command_id, Some(session_id), accepted, None),
            Ok(MachineFrame::Event {
                event:
                    machine_wire::MachineEvent::AdapterResponse {
                        request_id,
                        accepted,
                        payload,
                        ..
                    },
            }) => (request_id, None, accepted, payload),
            _ => return Ok(false),
        };
        if !id.starts_with(machine_link::CLEANUP_PREFIX) {
            return Ok(false);
        }
        let mut work = self.reclaims.lock().unwrap();
        let Some(session) = work.steps.iter().find_map(|(s, step)| {
            matches!(step,Step::Asked(key,_,line,retiring)
            if key==&id && *line==conn && *retiring==ack.is_none())
            .then(|| s.clone())
        }) else {
            return Ok(true);
        };
        let Some((service, _)) = work.owner.clone() else {
            return Ok(true);
        };
        let Some(Remains { machine, tree, .. }) = service
            .remains()
            .map_err(|_| Error::Storage)?
            .into_iter()
            .find(|r| r.session == session)
        else {
            return Ok(true);
        };
        if !self
            .peers
            .get(&machine)
            .is_some_and(|p| std::ptr::eq(p.as_ref(), peer))
        {
            return Ok(true);
        }
        let mut wait = SOON;
        let reason = if let Some(target) = ack {
            if target != session {
                return Ok(true);
            }
            if accepted && tree.is_some() {
                work.steps.insert(session, Step::Told);
                return Ok(true);
            }
            (!accepted).then_some(
                "The Machine did not confirm a durable session end. Check its deletion writer.",
            )
        } else {
            let answer = payload
                .as_ref()
                .filter(|v| accepted && v["retire"] == session)
                .and_then(|v| v["outcome"].as_str());
            match answer {
                Some("absent") => None,
                Some(s) if !s.trim().is_empty() && s.len() <= 4096 => {
                    wait = LATER;
                    Some(s)
                }
                _ => Some(
                    "The Machine could not verify ownership or safe removal. Check its version and Git checkout.",
                ),
            }
        };
        if let Some(reason) = reason {
            work.reasons.insert(session.clone(), reason.into());
            work.steps
                .insert(session, Step::Wait(Instant::now() + wait));
        } else {
            service.cleaned(&session).map_err(|_| Error::Storage)?;
            work.steps.remove(&session);
            work.reasons.remove(&session);
        }
        Ok(true)
    }
}
