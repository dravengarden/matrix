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
    if scope(&grant.grant_id).is_none() {
        return false;
    }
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
    pub fn cancel(&self, parent: &str) {
        self.0.lock().retain(|_, read| read.parent != parent);
    }

    pub(super) fn retain_active(&self, retired: &mut Vec<(String, Gateway)>) {
        let reads = self.0.lock();
        retired.retain(|(id, _)| reads.values().any(|read| read.original == *id));
    }
}

// Gateway revocation can drop the forwarding future at any await.
struct Ticket<'a>(&'a CallHost, &'a str);
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.0.reads.0.lock().remove(self.1);
        self.0.pending.lock().remove(self.1);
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
        id: &str,
        previous: Option<u64>,
        end: Instant,
    ) -> Option<(u64, oneshot::Receiver<Value>)> {
        loop {
            {
                let installed = self.installed.lock();
                let entry = installed.get(&grant.parent_session_id)?;
                if Instant::now() >= end
                    || (entry.grant_id != grant.grant_id
                        && !entry.retired.iter().any(|(id, _)| id == &grant.grant_id))
                {
                    return None;
                }
                let line = self.uplink.lock();
                if let Some(c) = line.as_ref()
                    && Some(c.id) != previous
                    && !c.events.is_closed()
                    && entry.confirmed_on == Some(c.id)
                {
                    let mut grant = grant.clone();
                    grant.grant_id.clone_from(&entry.grant_id);
                    let (tx, rx) = oneshot::channel();
                    self.pending.lock().insert(id.to_owned(), tx);
                    if c.events
                        .send(MachineEvent::ManagedCall {
                            request_id: id.to_owned(),
                            grant,
                            action: Box::new(bounded(action, end)),
                        })
                        .is_err()
                    {
                        self.pending.lock().remove(id);
                        return None;
                    }
                    return Some((c.id, rx));
                }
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
            if reads.len() >= 32
                || reads
                    .values()
                    .filter(|r| r.parent == grant.parent_session_id)
                    .count()
                    >= 4
            {
                return unavailable();
            }
            reads.insert(
                id.clone(),
                Waiting {
                    parent: grant.parent_session_id.clone(),
                    original: grant.grant_id.clone(),
                    _stop: stop,
                },
            );
        }
        let _ticket = Ticket(self, &id);
        let read = async {
            let mut previous = None;
            while let Some((line, rx)) = self.on_line(&grant, &action, &id, previous, end).await {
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
