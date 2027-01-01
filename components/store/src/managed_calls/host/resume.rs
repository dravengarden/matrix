//! Until the original deadline, with the same request and operation IDs.
//! The scope is not authority. The new grant and current worker are checked
//! again by the service. Old grant formats keep their original behaviour.
use super::*;
use tokio::time::{Instant, sleep, timeout_at};

fn scope(id: &str) -> Option<&str> {
    let (identity, nonce) = id.strip_prefix("g-")?.split_once('-')?;
    (identity.len() == 64
        && nonce.len() == 32
        && identity
            .bytes()
            .chain(nonce.bytes())
            .all(|b| b.is_ascii_hexdigit()))
    .then_some(identity)
}

pub(super) fn same_scope(old: &str, new: &str) -> bool {
    scope(old).is_some_and(|s| Some(s) == scope(new))
}

pub(super) fn eligible(grant: &Grant, action: &Action) -> bool {
    scope(&grant.grant_id).is_some() && pure_read(action)
}

pub(crate) fn pure_read(action: &Action) -> bool {
    match action {
        Action::AgentStatus {}
        | Action::AgentRead { .. }
        | Action::Inspect { .. }
        | Action::Observe { .. }
        | Action::Wait { .. }
        | Action::Result { .. } => true,
        // calls.result with call_id can deliver files. Never infer purity
        // from an absent operation number or a family prefix.
        Action::AgentInvoke {
            action,
            peer_wait_ms: None,
            ..
        } => matches!(
            action.as_str(),
            "calls.list"
                | "calls.capabilities"
                | "calls.inspect"
                | "calls.get"
                | "calls.observe"
                | "calls.wait"
                | "api.help"
                | "control.list"
                | "control.describe"
                | "control.read"
                | "models.resolve"
                | "session.info"
                | "session.usage"
                | "session.queue"
                | "session.drafts"
                | "session.message"
                | "session.events"
                | "session.history"
                | "session.event"
                | "session.search"
                | "sessions.list"
                | "sessions.info"
                | "sessions.usage"
                | "sessions.queue"
                | "sessions.drafts"
                | "sessions.message"
                | "sessions.events"
                | "sessions.history"
                | "sessions.event"
                | "sessions.search"
                | "documents.list"
                | "documents.read"
                | "docs.list"
                | "docs.read"
                | "machines.list"
                | "machines.read"
                | "usage.list"
                | "usage.read"
                | "usage.diagnostics"
                | "configuration.schema"
                | "configuration.read"
        ),
        _ => false,
    }
}

// Do not start a new seven-second poll just before the original client
// expires. Leave invalid values untouched for the normal service validator.
fn bounded(action: &Action, end: Instant) -> Action {
    let mut request = action.clone();
    let left = end.saturating_duration_since(Instant::now() + Duration::from_secs(1));
    let limit = u64::try_from(left.as_millis()).unwrap_or(u64::MAX);
    match &mut request {
        Action::Wait { timeout_ms, .. } if *timeout_ms <= 60000 => {
            *timeout_ms = limit.min(*timeout_ms)
        }
        Action::AgentInvoke {
            action, arguments, ..
        } if action == "calls.wait" => {
            if let Some(args) = arguments.as_object_mut()
                && let Some(ms @ 0..=60000) =
                    args.get("timeout_ms").map_or(Some(30000), Value::as_u64)
            {
                args.insert("timeout_ms".into(), json!(limit.min(ms)));
            }
        }
        _ => {}
    }
    request
}

struct Waiting {
    parent: String,
    original: String,
    parked: bool,
    _stop: oneshot::Sender<()>,
}

/// The broker can end pending reads but cannot submit calls or install grants.
#[derive(Clone, Default)]
pub struct ReadStops(Arc<Mutex<HashMap<String, Waiting>>>);

impl ReadStops {
    #[cfg(test)]
    pub(super) fn empty(&self) -> bool {
        self.0.lock().is_empty()
    }
    // Track every active read for cancellation and socket retirement, but
    // charge only reads actually waiting for a replacement line or grant.
    fn park(&self, id: &str, parent: &str) -> Result<(), ()> {
        let mut active = self.0.lock();
        let parked = active.values().filter(|r| r.parked);
        if parked.clone().count() >= 32 || parked.filter(|r| r.parent == parent).count() >= 16 {
            return Err(());
        }
        if let Some(read) = active.get_mut(id) {
            read.parked = true;
        }
        Ok(())
    }

    pub fn cancel(&self, parent: &str) {
        self.0.lock().retain(|_, read| read.parent != parent);
    }

    pub(super) fn retain_active(&self, retired: &mut Vec<(String, Gateway)>) {
        let reads = self.0.lock();
        retired.retain(|(id, _)| reads.values().any(|read| read.original == *id));
    }
}

// Gateway revocation can drop the forwarding future at any await.
struct Ticket<'a> {
    host: &'a CallHost,
    id: &'a str,
    program: Option<(u64, Grant)>,
}
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.host.reads.0.lock().remove(self.id);
        if self.host.pending.lock().remove(self.id).is_none() {
            return;
        }
        // Only an unanswered read program on its original line. The local
        // tool cannot assign request IDs. An older service simply refuses
        // the unknown action, with no change to the wire or to any write.
        if let Some((line, grant)) = self.program.take()
            && let Some(c) = self.host.uplink.lock().as_ref().filter(|c| c.id == line)
        {
            let _ = c.events.send(MachineEvent::ManagedCall {
                request_id: format!("cancel-program-{}", self.id),
                grant,
                action: Box::new(Action::AgentInvoke {
                    action: "programs.cancel".into(),
                    arguments: Value::Null,
                    operation: None,
                    peer_wait_ms: None,
                }),
            });
        }
    }
}

impl CallHost {
    pub fn read_stops(&self) -> ReadStops {
        self.reads.clone()
    }

    async fn on_line(
        &self,
        grant: &Grant,
        action: &Action,
        ticket: &mut Ticket<'_>,
        previous: Option<u64>,
        end: Instant,
    ) -> Result<(u64, oneshot::Receiver<Value>), Value> {
        let unavailable = || refusal("gateway_unavailable", "not_submitted");
        let id = ticket.id;
        let mut parked = false;
        loop {
            {
                let installed = self.installed.lock();
                let entry = installed
                    .get(&grant.parent_session_id)
                    .ok_or_else(unavailable)?;
                if Instant::now() >= end
                    || (entry.grant_id != grant.grant_id
                        && !entry.retired.iter().any(|(id, _)| id == &grant.grant_id))
                {
                    return Err(unavailable());
                }
                let line = self.uplink.lock();
                if let Some(c) = line.as_ref()
                    && Some(c.id) != previous
                    && !c.events.is_closed()
                    && entry.confirmed_on == Some(c.id)
                {
                    let mut active = self.reads.0.lock();
                    active.get_mut(id).ok_or_else(unavailable)?.parked = false;
                    let mut grant = grant.clone();
                    grant.grant_id.clone_from(&entry.grant_id);
                    let (tx, rx) = oneshot::channel();
                    self.pending.lock().insert(id.to_owned(), tx);
                    if matches!(action, Action::AgentRead { .. }) && grant.agent_actions {
                        ticket.program = Some((c.id, grant.clone()));
                    }
                    if c.events
                        .send(MachineEvent::ManagedCall {
                            request_id: id.to_owned(),
                            grant,
                            action: Box::new(bounded(action, end)),
                        })
                        .is_err()
                    {
                        self.pending.lock().remove(id);
                        return Err(unavailable());
                    }
                    return Ok((c.id, rx));
                }
            }
            if !parked {
                self.reads.park(id, &grant.parent_session_id).map_err(|()| {
                    let mut error = refusal("read_resume_limit", if previous.is_some() {"unknown"} else {"not_submitted"});
                    error["error"]["message"] = json!("The reconnect queue is full (16 reads per session, 32 per Machine). This read will not resume. Ask again when connected.");
                    error
                })?;
                parked = true;
            }
            sleep(Duration::from_millis(50)).await;
        }
    }

    pub(super) async fn read_across_cut(
        &self,
        grant: Grant,
        action: Action,
        id: String,
        wait: Duration,
    ) -> Value {
        let end = Instant::now() + wait.min(Duration::from_secs(90));
        let unavailable = || refusal("gateway_unavailable", "not_submitted");
        let (stop, cancelled) = oneshot::channel();
        {
            let installed = self.installed.lock();
            if !installed
                .get(&grant.parent_session_id)
                .is_some_and(|e| e.grant_id == grant.grant_id)
            {
                return unavailable();
            }
            let mut reads = self.reads.0.lock();
            reads.insert(
                id.clone(),
                Waiting {
                    parent: grant.parent_session_id.clone(),
                    original: grant.grant_id.clone(),
                    parked: false,
                    _stop: stop,
                },
            );
        }
        let mut ticket = Ticket {
            host: self,
            id: &id,
            program: None,
        };
        let read = async {
            let mut previous = None;
            loop {
                let (line, rx) = match self
                    .on_line(&grant, &action, &mut ticket, previous, end)
                    .await
                {
                    Ok(sent) => sent,
                    Err(reply) => return reply,
                };
                match rx.await {
                    Ok(value) if value["schema"].as_u64() == Some(1) => return value,
                    Err(_) => previous = Some(line),
                    _ => break,
                }
            }
            unavailable()
        };
        tokio::select! {
            biased;
            _ = cancelled => unavailable(),
            result = timeout_at(end, read) => result.unwrap_or_else(|_| unavailable()),
        }
    }
}
