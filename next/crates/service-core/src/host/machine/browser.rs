//! What each Machine last said about its browsers, on its present line only.
//! Taken over from the browser coordinator of the old service. Nothing of it
//! is stored: a new line starts from nothing and is asked again.
use super::{Connection, Machines, Peer};
use aside::Mutex;
use axum::extract::ws::WebSocket;
use machine_link::Error;
use machine_wire::{
    BrowserCapability, BrowserNetwork, MachineEvent,
    browser::{Command, Event, InstanceRef, State, StateEvent},
};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};

const TOKEN: Duration = Duration::from_secs(30);
const WAITING: usize = 32;
/// Another write goes first. It is over in milliseconds.
const BUSY: Duration = Duration::from_secs(2);

type Answer = Option<StateEvent>;

struct Viewer {
    attachment: String,
    incarnation: u64,
    /// The Machine has not confirmed the attachment yet.
    pending: bool,
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct Known {
    line: Option<Connection>,
    capability: Option<BrowserCapability>,
    seen: BTreeMap<String, StateEvent>,
    waiting: BTreeMap<String, oneshot::Sender<Answer>>,
    pairings: BTreeMap<String, (Instant, oneshot::Sender<WebSocket>)>,
    viewers: BTreeMap<String, Viewer>,
}

#[derive(Default)]
pub(super) struct Browsers(Mutex<Known>);

fn live(state: State) -> bool {
    state != State::Hibernated
}

impl Known {
    fn observe(&mut self, event: &StateEvent) {
        let key = event.instance.account_id.as_str();
        let named = !event.instance.instance_id.is_empty();
        // An answer about an older instance, or about none, hides no live one.
        let replaces = self.seen.get(key).is_none_or(|old| {
            !live(old.state)
                || ((event.state.running() || named)
                    && old.instance.incarnation <= event.instance.incarnation)
        });
        if replaces {
            self.record(event);
        }
        self.end_mismatched(event);
    }

    /// The reason beside a running browser is the outcome of one command, not
    /// the condition of the browser. Its caller gets it with the answer.
    fn record(&mut self, event: &StateEvent) {
        let mut kept = event.clone();
        if kept.state.running() {
            kept.reason = None;
        }
        self.seen
            .insert(kept.instance.account_id.as_str().to_owned(), kept);
    }

    fn end_mismatched(&mut self, event: &StateEvent) {
        let key = event.instance.account_id.as_str();
        let Some(viewer) = self.viewers.get(key) else {
            return;
        };
        if event.instance.instance_id.is_empty() || event.instance.incarnation < viewer.incarnation
        {
            return;
        }
        let over = event.instance.incarnation != viewer.incarnation
            || !matches!(event.state, State::Detached | State::Attached)
            || (!viewer.pending
                && (event.state != State::Attached
                    || event.attachment_id.as_ref() != Some(&viewer.attachment)));
        if over {
            self.cancel(key);
        }
    }

    fn cancel(&mut self, key: &str) {
        if let Some(viewer) = self.viewers.remove(key) {
            viewer.cancel.send_replace(true);
        }
    }

    fn capability(&mut self, capability: Option<BrowserCapability>) {
        self.capability = capability;
        if self.ready().is_err() {
            self.viewers.values().for_each(|v| {
                v.cancel.send_replace(true);
            });
            self.viewers.clear();
        }
    }

    /// Only a Machine that runs a browser without IPv6 may open one, as today.
    fn ready(&self) -> Result<&BrowserCapability, &'static str> {
        let capability = self
            .capability
            .as_ref()
            .ok_or("browser_machine_unavailable")?;
        let ipv4 = capability.supports_ipv4_only == Some(true)
            || capability.network == Some(BrowserNetwork::Ipv4OnlyV1);
        if capability.available && ipv4 {
            Ok(capability)
        } else {
            Err("browser_host_requirements")
        }
    }
}

impl Browsers {
    pub(super) fn connected(&self, line: Connection, capability: Option<BrowserCapability>) {
        self.disconnected();
        let mut known = self.0.lock().unwrap();
        known.line = Some(line);
        known.capability = capability;
    }

    pub(super) fn disconnected(&self) {
        let mut known = self.0.lock().unwrap();
        for viewer in known.viewers.values() {
            viewer.cancel.send_replace(true);
        }
        *known = Known::default();
    }

    /// True when the event is about a browser, also when nobody waits for it.
    pub(super) fn received(&self, event: &MachineEvent) -> bool {
        let mut known = self.0.lock().unwrap();
        match event {
            MachineEvent::Browser { browser } => {
                match browser {
                    Event::State(state) => {
                        known.observe(state);
                        if let Some(wait) = state
                            .request_id
                            .as_ref()
                            .and_then(|id| known.waiting.remove(id))
                        {
                            let _ = wait.send(Some(state.clone()));
                        }
                    }
                    Event::Capability(capability) => known.capability(Some(capability.clone())),
                    Event::CapabilityLost => known.capability(None),
                }
                true
            }
            // Its text is not looked at. It may come from the browser.
            MachineEvent::CommandResult {
                request_id,
                accepted,
                ..
            } => {
                if !accepted && let Some(wait) = known.waiting.remove(request_id) {
                    let _ = wait.send(None);
                }
                request_id.starts_with("browser-")
            }
            _ => false,
        }
    }
}

/// An attachment that no other viewer can take without saying so.
pub(in crate::host) struct Held {
    pub line: Connection,
    pub before: StateEvent,
    pub socket: oneshot::Receiver<WebSocket>,
    pub cancelled: watch::Receiver<bool>,
}

impl Machines {
    fn browsers(&self, machine: &str) -> Option<&Browsers> {
        self.peers.get(machine).map(|p| &p.browsers)
    }

    /// Whether this Machine can open a browser now, and what it runs.
    pub(in crate::host) fn browser_ready(
        &self,
        machine: &str,
    ) -> Result<BrowserCapability, &'static str> {
        let browsers = self.browsers(machine).ok_or("machine_unavailable")?;
        let known = browsers.0.lock().unwrap();
        known.line.ok_or("machine_unavailable")?;
        known.ready().cloned()
    }

    pub(in crate::host) fn browser_seen(&self, machine: &str, account: &str) -> Answer {
        let known = self.browsers(machine)?.0.lock().unwrap();
        known.seen.get(account).cloned()
    }

    /// Exactly the instance that the page shows, on the present line.
    pub(in crate::host) fn browser_named(
        &self,
        machine: &str,
        instance: &InstanceRef,
    ) -> Result<StateEvent, &'static str> {
        let seen = self
            .browser_seen(machine, instance.account_id.as_str())
            .ok_or("browser_not_running")?;
        if seen.instance != *instance {
            return Err("browser_instance_changed");
        }
        Ok(seen)
    }

    /// The answer to a query or a reset stands also over a live observation.
    pub(in crate::host) fn browser_answered(&self, machine: &str, event: &StateEvent) {
        let Some(browsers) = self.browsers(machine) else {
            return;
        };
        let mut known = browsers.0.lock().unwrap();
        let key = event.instance.account_id.as_str();
        if (known.seen.get(key)).is_some_and(|old| old.observed_at_ms > event.observed_at_ms) {
            return;
        }
        known.record(event);
        if event.instance.instance_id.is_empty() {
            known.cancel(key);
        } else {
            known.end_mismatched(event);
        }
    }

    /// Takes the display of one running instance for a viewer.
    pub(in crate::host) fn browser_hold(
        &self,
        machine: &str,
        instance: &InstanceRef,
        attachment: &str,
        token: String,
        takeover: bool,
    ) -> Result<Held, &'static str> {
        let before = self.browser_named(machine, instance)?;
        if !matches!(before.state, State::Detached | State::Attached) {
            return Err("browser_not_running");
        }
        let browsers = self.browsers(machine).ok_or("machine_unavailable")?;
        let mut known = browsers.0.lock().unwrap();
        known.ready()?;
        let line = known.line.ok_or("machine_unavailable")?;
        let key = instance.account_id.as_str();
        let taken = before.state == State::Attached || known.viewers.contains_key(key);
        if taken && !takeover {
            return Err("browser_attached");
        }
        known.cancel(key);
        let (cancel, cancelled) = watch::channel(false);
        known.viewers.insert(
            key.to_owned(),
            Viewer {
                attachment: attachment.to_owned(),
                incarnation: instance.incarnation,
                pending: true,
                cancel,
            },
        );
        // The Machine dials as soon as it has the token.
        let (deliver, socket) = oneshot::channel();
        known
            .pairings
            .retain(|_, (made, wait)| made.elapsed() < TOKEN && !wait.is_closed());
        known.pairings.insert(token, (Instant::now(), deliver));
        Ok(Held {
            line,
            before,
            socket,
            cancelled,
        })
    }

    pub(in crate::host) fn browser_confirm(&self, machine: &str, key: &str, attachment: &str) {
        if let Some(browsers) = self.browsers(machine)
            && let Some(viewer) = browsers.0.lock().unwrap().viewers.get_mut(key)
            && viewer.attachment == attachment
        {
            viewer.pending = false;
        }
    }

    pub(in crate::host) fn browser_release(&self, machine: &str, key: &str, attachment: &str) {
        if let Some(browsers) = self.browsers(machine) {
            let mut known = browsers.0.lock().unwrap();
            if (known.viewers.get(key)).is_some_and(|v| v.attachment == attachment) {
                known.viewers.remove(key);
            }
        }
    }

    /// The viewer behind this token. A token works once and for 30 seconds,
    /// and only while the line of the Machine that got it stands.
    pub(in crate::host) fn browser_paired(
        &self,
        token: &str,
    ) -> Option<oneshot::Sender<WebSocket>> {
        self.peers.values().find_map(|p| {
            let (made, wait) = p.browsers.0.lock().unwrap().pairings.remove(token)?;
            (made.elapsed() < TOKEN).then_some(wait)
        })
    }

    /// `line` keeps a command of a viewer on the line it was attached on.
    pub(in crate::host) async fn browser_command(
        self: &Arc<Self>,
        machine: &str,
        line: Option<Connection>,
        command: Command,
        patience: Duration,
    ) -> Answer {
        let peer = self.peers.get(machine)?.clone();
        let id = format!("browser-{}", random()?);
        let (tx, answer) = oneshot::channel();
        {
            let mut known = peer.browsers.0.lock().unwrap();
            known.waiting.retain(|_, wait| !wait.is_closed());
            if known.waiting.len() >= WAITING || (line.is_some() && known.line != line) {
                return None;
            }
            known.waiting.insert(id.clone(), tx);
        }
        peer.browser_send(line, &id, command).await.ok()?;
        tokio::time::timeout(patience, answer).await.ok()?.ok()?
    }

    /// A renewal has no answer. The next one follows in ten seconds.
    pub(in crate::host) async fn browser_lease(
        self: &Arc<Self>,
        machine: &str,
        line: Connection,
        command: Command,
    ) -> bool {
        let (Some(peer), Some(id)) = (self.peers.get(machine), random()) else {
            return false;
        };
        let id = format!("browser-{id}");
        peer.clone()
            .browser_send(Some(line), &id, command)
            .await
            .is_ok()
    }
}

impl Peer {
    async fn browser_send(
        self: Arc<Self>,
        line: Option<Connection>,
        id: &str,
        command: Command,
    ) -> Result<(), Error> {
        let line = line
            .or(self.browsers.0.lock().unwrap().line)
            .ok_or(Error::Closed)?;
        let end = Instant::now() + BUSY;
        loop {
            let (peer, id, command) = (self.clone(), id.to_owned(), command.clone());
            let sent = tokio::task::spawn_blocking(move || peer.link.browser(line, id, command))
                .await
                .map_err(|_| Error::Closed)?;
            match sent {
                Err(Error::Busy) if Instant::now() < end => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                sent => return sent,
            }
        }
    }
}

/// 128 bits, in letters that a Machine takes for a token and for a name.
pub(in crate::host) fn random() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(bytes)))
}
