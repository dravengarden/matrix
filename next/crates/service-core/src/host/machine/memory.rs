//! Optional private relay on authenticated Machine sockets. A reply belongs
//! to one home connection. Neither bodies nor credentials enter the ledger.
//! Where the backend listens on this host, the service asks it directly.
mod backend;
use super::*;
pub(in crate::host) use backend::Backend;
use machine_wire::{MachineCommand, MachineEvent, MemoryResponse};
use tokio::sync::oneshot;

struct Pending {
    connection: Connection,
    send: oneshot::Sender<MemoryResponse>,
}

#[derive(Default)]
pub(super) struct Relay {
    pending: Mutex<BTreeMap<String, Pending>>,
    direct: Option<Arc<backend::Client>>,
}

impl Relay {
    pub(super) fn new(backend: Option<&Backend>) -> Self {
        Self {
            pending: Mutex::default(),
            direct: backend.map(|b| Arc::new(backend::Client::open(b))),
        }
    }

    pub(super) fn event(
        self: &Arc<Self>,
        home: Option<Arc<Peer>>,
        from: Arc<Peer>,
        id: Connection,
        event: MachineEvent,
    ) {
        match event {
            MachineEvent::MemoryRelayResponse {
                request_id,
                response,
            } => {
                if !home.is_some_and(|p| Arc::ptr_eq(&p, &from)) {
                    return;
                }
                let mut pending = self.pending.lock().unwrap();
                if pending.get(&request_id).is_some_and(|p| p.connection == id)
                    && let Some(row) = pending.remove(&request_id)
                {
                    let _ = row.send.send(response);
                }
            }
            MachineEvent::MemoryRelayRequest {
                request_id,
                session_id,
                agent_no,
                request,
            } => {
                if request_id.is_empty() || request_id.len() > 256 {
                    return;
                }
                let reply = |response| {
                    let _ = from
                        .link
                        .memory_reply(id, request_id.clone(), move || response);
                };
                if !request.valid() || agent_no.unwrap_or(1) != 1 {
                    return reply(denied());
                }
                let recall = request.path == "/v1/context";
                let seconds = if request.path == "/mcp" { 32 } else { 9 };
                let Some((service, machine, (identity, epoch))) =
                    from.routes.iter().find_map(|r| {
                        let service = r.memory_service()?;
                        Some((
                            service.clone(),
                            r.machine.clone(),
                            service
                                .memory_identity(&session_id, &r.machine, recall)
                                .ok()?,
                        ))
                    })
                else {
                    return reply(denied());
                };
                let asked = Asked {
                    service: service.clone(),
                    machine,
                    session: session_id.clone(),
                    recall,
                    identity: identity.clone(),
                    epoch,
                };
                if let Some(direct) = self.direct.clone() {
                    tokio::spawn(async move {
                        let response = direct.ask(&identity, &request).await;
                        asked.answer(from, id, request_id, response).await;
                    });
                    return;
                }
                let Some(home) = home else {
                    return reply(denied());
                };
                let Some(conn) = home.presence.lock().unwrap().active else {
                    service.memory_result(&session_id, false);
                    return reply(MemoryResponse::unavailable());
                };
                let mut bytes = [0; 24];
                if getrandom::fill(&mut bytes).is_err() {
                    return reply(MemoryResponse::unavailable());
                }
                let key = super::super::trust::digest(&format!("{bytes:?}"));
                let (send, receive) = oneshot::channel();
                {
                    let mut pending = self.pending.lock().unwrap();
                    if pending.len() >= 32 || pending.contains_key(&key) {
                        drop(pending);
                        service.memory_result(&session_id, false);
                        return reply(MemoryResponse::unavailable());
                    }
                    pending.insert(
                        key.clone(),
                        Pending {
                            connection: conn,
                            send,
                        },
                    );
                }
                if home
                    .link
                    .memory(
                        conn,
                        MachineCommand::MemoryRelay {
                            request_id: key.clone(),
                            identity,
                            request,
                        },
                    )
                    .is_err()
                {
                    self.pending.lock().unwrap().remove(&key);
                    service.memory_result(&session_id, false);
                    return reply(MemoryResponse::unavailable());
                }
                let relay = self.clone();
                tokio::spawn(async move {
                    let response = timeout(Duration::from_secs(seconds), receive)
                        .await
                        .ok()
                        .and_then(Result::ok);
                    relay.pending.lock().unwrap().remove(&key);
                    let response = response
                        .filter(|r| (200..600).contains(&r.status) && r.body.len() <= 1048576)
                        .unwrap_or_else(MemoryResponse::unavailable);
                    asked.answer(from, id, request_id, response).await;
                });
            }
            _ => {}
        }
    }
}

/// What was allowed when the question left. It is checked again at the answer.
struct Asked {
    service: crate::join::Joined,
    machine: String,
    session: String,
    recall: bool,
    identity: machine_wire::MemoryIdentity,
    epoch: u64,
}

impl Asked {
    async fn answer(self, to: Arc<Peer>, on: Connection, request: String, got: MemoryResponse) {
        let _ = spawn_blocking(move || {
            let report = self.service.clone();
            let session = self.session.clone();
            let sent = to.link.memory_reply(on, request, move || {
                if !self
                    .service
                    .memory_identity(&self.session, &self.machine, self.recall)
                    .is_ok_and(|now| now.1 == self.epoch && now.0 == self.identity)
                {
                    return denied();
                }
                self.service.memory_result(&self.session, got.status < 500);
                got
            });
            if matches!(sent, Err(Error::Limit)) {
                report.memory_result(&session, false);
            }
        })
        .await;
    }
}

fn denied() -> MemoryResponse {
    MemoryResponse {
        status: 403,
        body: r#"{"error":"memory_disabled"}"#.into(),
    }
}
