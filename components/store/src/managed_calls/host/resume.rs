//! At most one replacement line, with the same request and operation IDs.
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
        } if action == "calls.wait" && limit < 7000 => {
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

impl CallHost {
    async fn on_line(
        &self,
        grant: &mut Grant,
        action: &Action,
        id: &str,
        previous: Option<u64>,
        end: Instant,
    ) -> Option<(u64, oneshot::Receiver<Value>)> {
        let until = end.min(Instant::now() + Duration::from_secs(6));
        loop {
            {
                let installed = self.installed.lock();
                let entry = installed.get(&grant.parent_session_id)?;
                if Instant::now() >= until
                    || (entry.grant_id != grant.grant_id
                        && !entry
                            .retired
                            .as_ref()
                            .is_some_and(|(id, _)| id == &grant.grant_id))
                {
                    return None;
                }
                let line = self.uplink.lock();
                if let Some(c) = line.as_ref()
                    && Some(c.id) != previous
                    && !c.events.is_closed()
                    && entry.confirmed_on == Some(c.id)
                {
                    grant.grant_id.clone_from(&entry.grant_id);
                    let (tx, rx) = oneshot::channel();
                    self.pending.lock().insert(id.to_owned(), tx);
                    if c.events
                        .send(MachineEvent::ManagedCall {
                            request_id: id.to_owned(),
                            grant: grant.clone(),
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
        mut grant: Grant,
        action: Action,
        id: String,
        wait: Duration,
    ) -> Value {
        let end = Instant::now() + wait;
        let mut previous = None;
        while let Some((line, rx)) = self.on_line(&mut grant, &action, &id, previous, end).await {
            let result = timeout_at(end, rx).await;
            self.pending.lock().remove(&id);
            match result {
                Ok(Ok(value)) if value["schema"].as_u64() == Some(1) => return value,
                Ok(Err(_)) if previous.is_none() => previous = Some(line),
                _ => break,
            }
        }
        refusal("gateway_unavailable", "not_submitted")
    }
}
