//! Machine browser commands, leases and observations on the exact
//! authenticated connection.

use std::sync::Arc;

use parking_lot::RwLockWriteGuard;

use super::{
    ConnectionToken, LiveState, MachineControl, PendingRequestGuard, Reply, ReplyKind,
    RequestBinding,
};
use crate::machine_protocol::{MachineCommand, PluginInventory, machine_browser};

/// Consumer of Machine browser observations, with the exact connection that
/// reported them so the consumer can scope what it caches to that
/// connection's lifetime. Invoked outside every correlation lock; the events
/// name accounts and never enter the shared diagnostics history.
pub type BrowserObserver = Arc<dyn Fn(&ConnectionToken, &machine_browser::Event) + Send + Sync>;
/// Consumer notified when a Machine answers a browser request with a
/// `CommandResult` (including late refusals after the caller's HTTP timeout).
/// Returns `true` if `request_id` belonged to a tracked browser command so
/// its payload never enters shared diagnostics history.
pub type BrowserResultObserver = Arc<dyn Fn(&ConnectionToken, &str) -> bool + Send + Sync>;

/// Why [`MachineControl::browser_command_checked`] did not receive a browser
/// state event: either the command was enqueued and its outcome is uncertain
/// (Controller wait timed out or the connection closed after dispatch while the
/// Machine may still execute it), or dispatch/execution definitely failed
/// (never enqueued, or explicitly rejected by the Machine).
#[derive(Debug)]
pub enum BrowserCommandError {
    Uncertain(String),
    Definite(String),
}

impl BrowserCommandError {
    pub fn into_message(self) -> String {
        match self {
            Self::Uncertain(detail) | Self::Definite(detail) => detail,
        }
    }
}

impl std::fmt::Display for BrowserCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Uncertain(detail) | Self::Definite(detail) => f.write_str(detail),
        }
    }
}

/// The exact inventory used to resolve an own-account Open. A missing
/// slot in a reported inventory also needs a fence against installation.
pub struct BrowserInventory {
    pub(super) revision: Arc<()>,
    pub plugin: Option<PluginInventory>,
}

impl MachineControl {
    /// Refuse stale connections, absent reports and ambiguous slots.
    #[must_use]
    pub fn browser_inventory_on(
        &self,
        connection: &ConnectionToken,
        provider: &str,
    ) -> Option<BrowserInventory> {
        let live = self.live.read();
        if !live.is_current(connection) {
            return None;
        }
        let inventory = live.plugin_inventory.get(connection.machine_id())?;
        let mut slots = inventory.plugins.iter().filter(|p| p.plugin_id == provider);
        let plugin = slots.next().cloned();
        slots.next().is_none().then(|| BrowserInventory {
            revision: Arc::clone(&inventory.revision),
            plugin,
        })
    }

    /// Install the consumer of Machine browser observations.
    pub fn set_browser_observer(&self, observer: BrowserObserver) {
        *self.browser_observer.write() = Some(observer);
    }

    /// Install the consumer of Machine `CommandResult` replies that settle
    /// tracked browser request fences.
    pub fn set_browser_result_observer(&self, observer: BrowserResultObserver) {
        *self.browser_result_observer.write() = Some(observer);
    }

    pub(super) fn notify_browser_result(&self, token: &ConnectionToken, request_id: &str) -> bool {
        let observer = self.browser_result_observer.read().clone();
        observer.is_some_and(|observer| observer(token, request_id))
    }

    /// Synchronously enqueue one Machine browser command on the exact
    /// authenticated connection so callers may release higher-level locks
    /// before awaiting the Machine reply via [`Self::await_browser_command`].
    pub fn begin_browser_command<'a>(
        &'a self,
        connection: &ConnectionToken,
        request_id: &str,
        command: machine_browser::Command,
    ) -> Result<
        (
            tokio::sync::oneshot::Receiver<Reply>,
            PendingRequestGuard<'a>,
        ),
        BrowserCommandError,
    > {
        self.begin_browser_command_on_inventory(connection, request_id, command, None)
    }

    /// Validate the same inventory revision under the enqueue lock.
    pub fn begin_browser_command_on_inventory<'a>(
        &'a self,
        connection: &ConnectionToken,
        request_id: &str,
        command: machine_browser::Command,
        inventory: Option<&BrowserInventory>,
    ) -> Result<
        (
            tokio::sync::oneshot::Receiver<Reply>,
            PendingRequestGuard<'a>,
        ),
        BrowserCommandError,
    > {
        self.begin_request(
            &connection.0.machine_id,
            request_id,
            MachineCommand::Browser {
                request_id: request_id.to_string(),
                browser: command,
            },
            ReplyKind::Browser,
            Some(match inventory {
                Some(inventory) => RequestBinding::BrowserInventory(connection, inventory),
                None => RequestBinding::Connection(connection),
            }),
        )
        .map_err(BrowserCommandError::Definite)
    }

    /// Await the reply of a command enqueued with [`Self::begin_browser_command`],
    /// distinguishing an uncertain post-enqueue outcome (timeout or closed
    /// channel) from a definite Machine rejection.
    pub async fn await_browser_command(
        rx: tokio::sync::oneshot::Receiver<Reply>,
        timeout: std::time::Duration,
    ) -> Result<machine_browser::StateEvent, BrowserCommandError> {
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Reply::Browser(Ok(state)))) => Ok(*state),
            Ok(Ok(Reply::Browser(Err(detail)))) => Err(BrowserCommandError::Definite(detail)),
            Ok(Ok(_)) => Err(BrowserCommandError::Definite(
                "Machine browser reply kind mismatch".into(),
            )),
            Ok(Err(_)) => Err(BrowserCommandError::Uncertain(
                "Machine browser response channel closed".into(),
            )),
            Err(_) => Err(BrowserCommandError::Uncertain(
                "Machine browser command timed out".into(),
            )),
        }
    }

    /// One Machine browser command on the exact authenticated connection,
    /// distinguishing an uncertain post-enqueue outcome (timeout or transport
    /// close while the Machine may still execute) from a definite pre-send or
    /// Machine-refusal failure.
    pub async fn browser_command_checked(
        &self,
        connection: &ConnectionToken,
        request_id: String,
        command: machine_browser::Command,
        timeout: std::time::Duration,
    ) -> Result<machine_browser::StateEvent, BrowserCommandError> {
        let (rx, _pending) = self.begin_browser_command(connection, &request_id, command)?;
        Self::await_browser_command(rx, timeout).await
    }

    /// One Machine browser command on the exact authenticated connection,
    /// answered by the browser state the Machine reports for it.
    pub async fn browser_command(
        &self,
        connection: &ConnectionToken,
        request_id: String,
        command: machine_browser::Command,
        timeout: std::time::Duration,
    ) -> Result<machine_browser::StateEvent, String> {
        self.browser_command_checked(connection, request_id, command, timeout)
            .await
            .map_err(BrowserCommandError::into_message)
    }

    /// Fire-and-forget attachment lease renewal; the Machine answers only a
    /// refusal, and that reaches the observer.
    pub fn browser_lease(
        &self,
        connection: &ConnectionToken,
        instance: machine_browser::InstanceRef,
        attachment_id: String,
        expires_at_ms: i64,
    ) -> Result<(), String> {
        let request_id = self.request_id("browser-lease")?;
        self.send_on_connection(
            connection,
            MachineCommand::Browser {
                request_id,
                browser: machine_browser::Command::Lease {
                    instance,
                    attachment_id,
                    expires_at_ms,
                },
            },
        )
    }

    /// Complete the typed waiter a browser state names, then hand the
    /// observation to the observer outside every correlation lock. Browser
    /// observations name accounts: they never enter the shared diagnostics
    /// history.
    pub(super) fn record_browser(
        &self,
        mut live: RwLockWriteGuard<'_, LiveState>,
        token: &ConnectionToken,
        browser: &machine_browser::Event,
    ) {
        if let machine_browser::Event::State(state) = browser
            && let Some(request_id) = state.request_id.as_deref()
        {
            live.complete(
                token,
                request_id,
                Reply::Browser(Ok(Box::new(state.clone()))),
            );
        }
        drop(live);
        let observer = self.browser_observer.read().clone();
        if let Some(observer) = observer {
            observer(token, browser);
        }
    }
}

impl LiveState {
    /// A `CommandResult` answering a browser command the Machine refused
    /// outright completes its typed waiter with the detail and nothing else.
    pub(super) fn refuse_browser(
        &mut self,
        token: &ConnectionToken,
        request_id: &str,
        detail: Option<&str>,
    ) -> bool {
        let refused = self.pending.get(request_id).is_some_and(|request| {
            request.connection.same(token) && request.kind == ReplyKind::Browser
        });
        if refused {
            let detail = detail
                .unwrap_or("Machine browser command rejected")
                .to_owned();
            self.complete(token, request_id, Reply::Browser(Err(detail)));
        }
        refused
    }
}
