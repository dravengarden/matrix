//! Optional private relay on authenticated Machine sockets. A reply belongs
//! to one home connection. Neither bodies nor credentials enter the ledger.
use super::*;
use machine_wire::{MachineCommand, MachineEvent, MemoryResponse};
use tokio::sync::oneshot;

struct Pending {
    connection: Connection,
    send: oneshot::Sender<MemoryResponse>,
}

#[derive(Default)]
pub(super) struct Relay {
    pending: Mutex<BTreeMap<String, Pending>>,
}

impl Relay {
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
                let expected = identity.clone();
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
                    let _ = spawn_blocking(move || {
                        let report = service.clone();
                        let session = session_id.clone();
                        let sent = from.link.memory_reply(id, request_id, move || {
                            if !service
                                .memory_identity(&session_id, &machine, recall)
                                .is_ok_and(|current| current.1 == epoch && current.0 == expected)
                            {
                                return denied();
                            }
                            service.memory_result(&session_id, response.status < 500);
                            response
                        });
                        if matches!(sent, Err(Error::Limit)) {
                            report.memory_result(&session, false);
                        }
                    })
                    .await;
                });
            }
            _ => {}
        }
    }
}

fn denied() -> MemoryResponse {
    MemoryResponse {
        status: 403,
        body: r#"{"error":"memory_disabled"}"#.into(),
    }
}
