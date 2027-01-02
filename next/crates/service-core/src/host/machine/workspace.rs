//! Only the Machine touches the source and checkout. A lost reply can be
//! recovered by asking for the same session on the same Machine.
use super::*;
use crate::join::{
    Joined,
    project::{self, Checkout},
};
use clock::Instant;
use machine_wire::execution as ex;

pub(super) type Pending = BTreeMap<String, Preparation>;
pub(super) struct Preparation {
    id: String,
    operation: Option<String>,
    attest: Option<project::colocated::Attestation>,
    service: Joined,
    db: Journal,
    root: String,
    name: String,
    machine: String,
    /// The tree of another session with which this one begins.
    base: Option<String>,
    since: Instant,
}

/// After this time the Machine has given up, so its answer is not awaited.
const LIMIT: Duration = Duration::from_secs(330);
impl Preparation {
    /// The copy takes the Git lock of its source tree, and a second one of the
    /// same tree would be refused. A lost answer frees the tree by its time,
    /// also if nobody asks for that session any more. A lost connection and a
    /// new service begin with none.
    fn copies(&self, base: &str) -> bool {
        self.base.as_deref() == Some(base) && self.since.elapsed() < LIMIT
    }
}

impl Machines {
    pub(in crate::host) fn prepared(
        &self,
        machine: &str,
        service: &Joined,
        session: &str,
        account: Option<&machine_wire::ProviderAccountId>,
    ) -> bool {
        let Some(peer) = self.peers.get(machine) else {
            return false;
        };
        let mut state = peer.presence.lock().unwrap();
        let (root, name, operation, attest) = match service.checkout(session) {
            Ok(Checkout::Legacy | Checkout::Remote(_)) => return true,
            Ok(Checkout::Ready(cwd)) => {
                let Some(account) = account else { return true };
                match service.attestation(session, machine, account, cwd) {
                    Ok(None) => return true,
                    Ok(Some(request)) => (
                        request.pending.source_path.clone(),
                        session.into(),
                        None,
                        Some(request),
                    ),
                    Err(_) => return false,
                }
            }
            Ok(Checkout::Prepare(root, name, op)) => (root, name, Some(op), None),
            Ok(Checkout::Round(call)) => {
                if let Some(conn) = state.active.filter(|_| {
                    state.away.is_none() && !*self.stop.borrow() && !self.db.needs_review()
                }) {
                    self.copy(peer.clone(), conn, machine, service, session, &call);
                }
                return false;
            }
            _ => return false,
        };
        let Some(conn) = state
            .active
            .filter(|_| state.away.is_none() && !*self.stop.borrow() && !self.db.needs_review())
        else {
            return false;
        };
        if let Some(work) = state.preparing.get(session) {
            if work.since.elapsed() >= LIMIT
                && if let Some(a) = &work.attest {
                    a.finish(&self.db, Err("Machine response timed out.".into()))
                        .is_ok()
                } else {
                    project::finish(
                        &self.db,
                        session,
                        machine,
                        &root,
                        &work.name,
                        None,
                        Err("Machine request timed out.".into()),
                    )
                    .is_ok()
                }
            {
                state.preparing.remove(session);
            }
            return false;
        }
        let mut bytes = [0; 16];
        if state.preparing.len() >= 16 || ids::fill(&mut bytes).is_err() {
            return false;
        }
        let Ok(base) = attest
            .is_none()
            .then(|| service.fork_tree(session))
            .transpose()
        else {
            return false;
        };
        let base = base.flatten();
        // The dispatcher looks again within a second.
        if base
            .as_ref()
            .is_some_and(|(base, _)| state.preparing.values().any(|p| p.copies(base)))
        {
            return false;
        }
        let id = format!("workspace-{:032x}", u128::from_be_bytes(bytes));
        let sent = match &attest {
            Some(a) => {
                peer.link
                    .attest_workspace(conn, id.clone(), a.pending.clone(), a.cwd.clone())
            }
            None => {
                let Some(op) = operation.as_deref() else {
                    return false;
                };
                let base = base.as_ref().map(|(tree, all)| (tree.as_str(), *all));
                peer.link
                    .prepare_workspace(conn, id.clone(), &name, &root, base, op)
            }
        };
        if sent.is_ok() {
            state.preparing.insert(
                session.into(),
                Preparation {
                    id,
                    operation,
                    attest,
                    service: service.clone(),
                    db: self.db.clone(),
                    root,
                    name,
                    machine: machine.into(),
                    base: base.map(|(tree, _)| tree),
                    since: Instant::now(),
                },
            );
        }
        false
    }
}

/// A Machine may need minutes for a large tree, as its own limits say.
const COPY: Duration = Duration::from_secs(330);
/// The pause before the same question, as in the old system.
const AGAIN: Duration = Duration::from_secs(5);

impl Machines {
    /// Asks once at a time for the files of a managed child. The answer goes
    /// to the ledger and wakes the start, which looks again by itself.
    fn copy(
        &self,
        peer: Arc<Peer>,
        conn: Connection,
        machine: &str,
        service: &Joined,
        child: &str,
        call: &str,
    ) {
        if !self.copies.lock().unwrap().insert(child.into()) {
            return;
        }
        let copies = self.copies.clone();
        let (id, machine, service) = (self.service_id.clone(), machine.to_owned(), service.clone());
        let (child, call) = (child.to_owned(), call.to_owned());
        tasks::spawn(async move {
            let asked = service.clone();
            let (of, which) = (child.clone(), call.clone());
            // Reading what it names can take a while, so no other start waits.
            let round = tasks::blocking(move || asked.read_round(&of, &which)).await;
            let pause = match round {
                Ok(Ok(None)) => false,
                Ok(Ok(Some(round))) => match peer.link.read_round(conn, &id, round.clone()) {
                    Ok(answer) => match timeout(COPY, answer).await {
                        Ok(Ok(ex::Response::ManagedRound { prepared })) => {
                            let kept = tasks::blocking({
                                let service = service.clone();
                                move || service.round_ready(&machine, &round, &prepared)
                            });
                            !matches!(kept.await, Ok(Ok(())))
                        }
                        Ok(Ok(ex::Response::ManagedRoundRefused { code })) => {
                            code == "child_busy"
                                || service.round_refused(&child, &call, &code).is_err()
                        }
                        Ok(Ok(_)) => service
                            .round_refused(&child, &call, "snapshot_unavailable")
                            .is_err(),
                        _ => true,
                    },
                    Err(_) => true,
                },
                _ => true,
            };
            if pause {
                clock::sleep(AGAIN).await;
            }
            copies.lock().unwrap().remove(&child);
            service.wake_dispatch();
        });
    }
}

#[derive(serde::Deserialize)]
struct Prepared {
    path: String,
    source_path: String,
    isolated: bool,
    created: bool,
    revision: Option<String>,
}
fn validate(
    session: &str,
    root: &str,
    operation: Option<&str>,
    payload: &serde_json::Value,
) -> Result<(String, bool), String> {
    let Some(p) = serde_json::from_value::<Prepared>(payload.clone()).ok() else {
        return Err("Invalid Machine workspace response.".into());
    };
    if !p.isolated
        || p.source_path != root
        || p.revision.is_none_or(|s| s.trim().is_empty())
        || !project::project_path(&p.path)
        || p.path.rsplit('/').next() != Some(session)
        || std::path::Path::new(&p.path).starts_with(root)
        || std::path::Path::new(root).starts_with(&p.path)
    {
        return Err("Machine did not return an isolated Git worktree for this session.".into());
    }
    let replay = operation.is_some_and(|op| payload["completed_operation"] == op)
        && payload["checkout_proof"]
            .as_str()
            .is_some_and(|proof| !proof.is_empty() && proof.len() <= 8192);
    Ok((p.path, p.created || replay))
}

pub(super) fn response(
    pending: &mut Pending,
    event: &machine_wire::MachineEvent,
) -> Result<Option<Joined>, Error> {
    let machine_wire::MachineEvent::AdapterResponse {
        request_id,
        accepted,
        payload,
        detail,
        ..
    } = event
    else {
        return Ok(None);
    };
    let Some((s, work)) = pending.iter().find(|(_, p)| &p.id == request_id) else {
        return Ok(None);
    };
    let result = if *accepted {
        payload
            .as_ref()
            .ok_or_else(|| "Missing workspace response.".to_string())
    } else {
        Err(public_detail(detail.as_deref().unwrap_or_default()))
    };
    if let Some(a) = &work.attest {
        a.finish(&work.db, result)
    } else {
        project::finish(
            &work.db,
            s,
            &work.machine,
            &work.root,
            &work.name,
            payload
                .as_ref()
                .filter(|_| work.service.erases())
                .and_then(|p| p["checkout_proof"].as_str()),
            result.and_then(|p| validate(&work.name, &work.root, work.operation.as_deref(), p)),
        )
    }
    .map_err(|_| Error::Storage)?;
    let session = s.clone();
    Ok(pending.remove(&session).map(|p| p.service))
}

// Keep the cause of a fetch failure, but discard URL credentials and paths.
fn public_detail(detail: &str) -> String {
    let text = detail
        .split_whitespace()
        .map(|word| {
            if word.contains("://") || word.contains('@') {
                "[address hidden]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        "Machine refused the workspace request.".into()
    } else {
        text.replace(char::is_control, " ")
    }
}
