//! What a Machine still has of deleted sessions. It hears of the deletion and
//! then of the checkout, which it removes only if nothing in it is unsaved.
//! Every step can be repeated, so a restart simply begins again.
use super::*;
use crate::join::{Joined, Remains};
use machine_wire::execution::{Cleanup, Event, Frame as Packet, Response};
use std::time::Instant;

const ANSWER: Duration = Duration::from_secs(60);
const SOON: Duration = Duration::from_secs(300);
const LATER: Duration = Duration::from_secs(6 * 3600);
const TOGETHER: usize = 4;

enum Step {
    /// The Machine was told, or asked for the checkout, under this ID.
    Asked(String, Instant),
    /// It knows, and the checkout can be asked for.
    Told,
    /// It was asked to remove what was there then.
    Wait(Instant),
}
impl Step {
    fn open(&self) -> bool {
        matches!(self, Self::Asked(_, at) if at.elapsed() < ANSWER)
    }
}
#[derive(Default)]
pub(super) struct Reclaims {
    owner: Option<(Joined, String)>,
    steps: BTreeMap<String, Step>,
    looked: BTreeMap<String, u32>,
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
            work.looked.retain(|s, _| open(s));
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
                None => false,
                Some(step) if step.open() => continue,
                Some(Step::Asked(..)) => false,
                Some(Step::Told) => true,
                Some(Step::Wait(at)) if *at <= Instant::now() => true,
                Some(Step::Wait(_)) => continue,
            };
            let Some(id) = random() else { continue };
            let sent = match &item.tree {
                Some(tree) if told => peer.link.clean_checkout(
                    conn,
                    id.clone(),
                    service_id.into(),
                    Cleanup::Inspect {
                        session_id: Some(tree.clone()),
                    },
                ),
                _ => peer.link.forget_session(conn, id.clone(), &item.session),
            };
            if sent.is_ok() {
                work.steps
                    .insert(item.session, Step::Asked(id, Instant::now()));
            }
        }
        Ok(())
    }

    /// Whether this frame answers one of the questions above.
    pub(super) fn reclaimed(
        &self,
        peer: &Peer,
        conn: Connection,
        text: &str,
    ) -> Result<bool, Error> {
        if !text.contains(machine_link::CLEANUP_PREFIX) {
            return Ok(false);
        }
        let mut work = self.reclaims.lock().unwrap();
        let find = |work: &Reclaims, id: &str| {
            work.steps
                .iter()
                .find(|(_, step)| matches!(step, Step::Asked(asked, _) if asked == id))
                .map(|(session, _)| session.clone())
        };
        let (id, response) = if let Ok(MachineFrame::Runtime {
            frame: machine_wire::Frame::CommandAck { command_id, .. },
        }) = machine_wire::decode(text)
        {
            (command_id, None)
        } else if let Ok(Packet::Event {
            event:
                Event::ExecutionResponse {
                    request_id,
                    response,
                },
        }) = Packet::decode(FromPeer::Machine, text)
        {
            (request_id, Some(*response))
        } else {
            return Ok(false);
        };
        let Some(session) = find(&work, &id) else {
            return Ok(true);
        };
        let Some((service, service_id)) = work.owner.clone() else {
            return Ok(true);
        };
        let Some(Remains { machine, tree, .. }) = service
            .remains()
            .map_err(|_| Error::Storage)?
            .into_iter()
            .find(|r| r.session == session)
        else {
            work.steps.remove(&session);
            return Ok(true);
        };
        let Some(response) = response else {
            // Even a refusal is no reason to leave the checkout. The Machine
            // checks again by itself what may still use it.
            if tree.is_none() {
                service.cleaned(&session).map_err(|_| Error::Storage)?;
                work.steps.remove(&session);
            } else {
                work.steps.insert(session, Step::Told);
            }
            return Ok(true);
        };
        let looks = work.looked.get(&session).copied().unwrap_or(0);
        let wait = if looks == 0 { SOON } else { LATER };
        let next = match response {
            Response::Worktrees { candidates } if candidates.is_empty() => {
                service.cleaned(&session).map_err(|_| Error::Storage)?;
                work.steps.remove(&session);
                return Ok(true);
            }
            Response::Worktrees { candidates } => {
                work.looked.insert(session.clone(), looks + 1);
                let mut mine = candidates
                    .into_iter()
                    .filter(|c| Some(&c.session_id) == tree.as_ref() && c.runtime == machine);
                let sent = match (mine.next(), mine.next(), random()) {
                    (Some(candidate), None, Some(id)) => peer
                        .link
                        .clean_checkout(conn, id, service_id, Cleanup::Reclaim { candidate })
                        .is_ok(),
                    _ => false,
                };
                Step::Wait(Instant::now() + if sent { wait } else { LATER })
            }
            _ => Step::Wait(Instant::now() + LATER),
        };
        work.steps.insert(session, next);
        Ok(true)
    }
}
