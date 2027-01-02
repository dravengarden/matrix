//! What a Machine still has of deleted sessions. It hears of the deletion and
//! then of the checkout, which it removes only if nothing in it is unsaved.
//! Every step can be repeated, so a restart simply begins again.
use super::*;
use crate::join::{Joined, Remains};
use machine_wire::execution as ex;

use std::time::Instant;

const ANSWER: Duration = Duration::from_secs(60);
const SOON: Duration = Duration::from_secs(300);
const LATER: Duration = Duration::from_secs(6 * 3600);
const TOGETHER: usize = 4;
/// When the children that read long ago are looked for, as in the old system.
const FIRST_LOOK: Duration = Duration::from_secs(600);
const EVERY: Duration = Duration::from_secs(3600);

enum Step {
    /// The Machine was told, or asked for the checkout, under this ID.
    Asked(String, Instant, Connection, bool),
    /// It knows, and the checkout can be asked for.
    Told,
    Closing(String, Instant, Connection),
    /// It was asked to remove what was there then.
    Wait(Instant),
}
impl Step {
    fn open(&self) -> bool {
        matches!(self, Self::Asked(_, at,..) | Self::Closing(_,at,_) if at.elapsed() < ANSWER)
    }
}
#[derive(Default)]
pub(super) struct Reclaims {
    owner: Option<Joined>,
    completed: std::collections::VecDeque<(String, String, Instant)>,
    steps: BTreeMap<String, Step>,
    reasons: BTreeMap<String, String>,
    look: Option<Instant>,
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

// A positive inventory of work merits a long wait. An unavailable worker,
// an interrupted inspection or an older Machine can clear much sooner.
fn retry_delay(reply: &serde_json::Value) -> Duration {
    if reply["retained"] == true {
        LATER
    } else {
        SOON
    }
}

#[test]
fn checkout_transient_retention_rechecks_in_minutes() {
    for reason in [
        "Worker exit is unconfirmed.",
        "A session or worker still uses this checkout.",
        "Files changed during inspection.",
    ] {
        assert_eq!(retry_delay(&serde_json::json!({"outcome":reason})), SOON);
    }
    for reason in [
        "Initialized submodule: sub",
        "1 commits outside the project HEAD: abc",
    ] {
        assert_eq!(
            retry_delay(&serde_json::json!({"outcome":reason, "retained":true})),
            LATER
        );
    }
}

impl Machines {
    pub(in crate::host) fn reclaim(&self, service: &Joined) -> Result<()> {
        if self.db.needs_review() || *self.stop.borrow() {
            return Ok(());
        }
        let due = {
            let mut work = self.reclaims.lock().unwrap();
            let now = Instant::now();
            *work.look.get_or_insert(now + FIRST_LOOK) <= now
        };
        if due {
            // A full batch is followed by the next one at once.
            let more = service.end_old_rounds(super::super::now())?;
            let next = if more { Duration::ZERO } else { EVERY };
            self.reclaims.lock().unwrap().look = Some(Instant::now() + next);
        }
        let left = service.remains()?;
        let images = service.image_debts()?;
        {
            let mut work = self.reclaims.lock().unwrap();
            let open = |s: &String| {
                left.iter().any(|r| r.session == *s) || images.iter().any(|(child, _)| child == s)
            };
            work.steps.retain(|s, _| open(s));
            work.reasons.retain(|s, _| open(s));
            work.owner = Some(service.clone());
            work.completed.retain(|(_, _, at)| at.elapsed() < SOON);
        }
        for (child, machine) in images {
            let Some(peer) = self.peers.get(&machine) else {
                continue;
            };
            let state = peer.presence.lock().unwrap();
            let Some(conn) = state.active.filter(|_| state.away.is_none()) else {
                continue;
            };
            let mut work = self.reclaims.lock().unwrap();
            if work.steps.values().filter(|s| s.open()).count() >= TOGETHER {
                break;
            }
            match work.steps.get(&child) {
                Some(Step::Closing(_, at, line)) if *line == conn && at.elapsed() < ANSWER => {
                    continue;
                }
                Some(Step::Closing(..)) => {
                    work.steps
                        .insert(child, Step::Wait(Instant::now() + Duration::from_secs(5)));
                    continue;
                }
                Some(Step::Wait(at)) if *at > Instant::now() => continue,
                _ => {}
            }
            let Some(id) = random() else { continue };
            if peer
                .link
                .close_image(conn, &self.service_id, id.clone(), &child)
                .is_ok()
            {
                work.steps
                    .insert(child, Step::Closing(id, Instant::now(), conn));
            }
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
                Some(Step::Asked(..)) => {
                    work.reasons.insert(
                        item.session.clone(),
                        "Reply lost. Waiting to check again.".into(),
                    );
                    work.steps.insert(
                        item.session,
                        Step::Wait(Instant::now() + Duration::from_secs(5)),
                    );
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
        let mut status = Vec::new();
        for row in rows {
            if row.tree.is_none() || row.owner.as_deref() != Some(subject) {
                continue;
            }
            let reason = if row.linked {
                "A linked copy or another session still needs it."
            } else if !matches!(away.get(&row.machine), Some(None)) {
                "Machine away. Waiting to check."
            } else if let Some(detail) = work.reasons.get(&row.session) {
                detail
            } else if row.request.is_none() {
                "The original Machine supplied no checkout identity. Manual inspection required."
            } else {
                "Waiting for the Machine to confirm removal."
            };
            status.push(serde_json::json!({"session":row.session,"reason":reason}));
        }
        for (owner, session, _) in &work.completed {
            if owner == subject && !status.iter().any(|v| v["session"] == *session) {
                status.push(serde_json::json!({"session":session,"absent":true}));
            }
        }
        Ok(status)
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
        if let Ok(ex::Frame::Event {
            event:
                ex::Event::ExecutionResponse {
                    request_id,
                    response,
                },
        }) = ex::Frame::decode(machine_wire::FromPeer::Machine, text)
            && request_id.starts_with(machine_link::CLEANUP_PREFIX)
        {
            let mut work = self.reclaims.lock().unwrap();
            let Some(child) = work.steps.iter().find_map(|(child, step)| {
                matches!(step,Step::Closing(id,_,line) if *id==request_id && *line==conn)
                    .then(|| child.clone())
            }) else {
                return Ok(false);
            };
            let Some(service) = work.owner.clone() else {
                return Ok(true);
            };
            let Some((_, machine)) = service
                .image_debts()
                .map_err(|_| Error::Storage)?
                .into_iter()
                .find(|(id, _)| id == &child)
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
            if matches!(*response, ex::Response::Closed) {
                service
                    .image_closed(&child, &machine)
                    .map_err(|_| Error::Storage)?;
                work.steps.remove(&child);
            } else {
                work.steps.insert(child, Step::Wait(Instant::now() + SOON));
            }
            return Ok(true);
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
        let Some(service) = work.owner.clone() else {
            return Ok(true);
        };
        let Some(Remains {
            machine,
            tree,
            owner,
            ..
        }) = service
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
            let reply = payload
                .as_ref()
                .filter(|v| accepted && v["retire"] == session);
            let answer = reply.and_then(|v| v["outcome"].as_str());
            match answer {
                Some("absent") => None,
                Some(s) if !s.trim().is_empty() && s.len() <= 4096 => {
                    wait = reply.map_or(SOON, retry_delay);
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
            if let Some(owner) = owner
                && tree.is_some()
            {
                if work.completed.len() == 64 {
                    work.completed.pop_front();
                }
                work.completed
                    .push_back((owner, session.clone(), Instant::now()));
            }
            work.steps.remove(&session);
            work.reasons.remove(&session);
        }
        Ok(true)
    }
}
