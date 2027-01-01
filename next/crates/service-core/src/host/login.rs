//! Only a verified profile can open the start gate. A missing answer to any
//! write is recoverable by observation, never by another automatic begin.
#[path = "login/limits.rs"]
mod limits;
#[path = "login/portable.rs"]
mod portable;
#[path = "login/records.rs"]
mod records;
#[path = "login/shared.rs"]
mod shared;
use super::{Account, Authority, Route, ac, now, protected};
use crate::account_client::generated::{AccountCommand as Command, LoginView};
use anyhow::{Context, Result, ensure};
use aside::Mutex;
use ledger::Journal;
pub(in crate::host) use limits::Answer;
use machine_wire::{
    AuthState, MachineCommand as Out, MachineEvent as Event, MachineFrame, PluginInventory,
};
use provider_plugins::{Package, Policy, ProfileCheck};
pub(crate) use records::Binding;
use records::{Records, Row};
use sha2::{Digest, Sha256};
pub(in crate::host) use shared::{Shared, google_ready, usage_ready};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Default)]
struct Live {
    recipient: Option<[u8; 32]>,
    line: u64,
    applying: Option<String>,
    device_identity: Option<String>,
    device: Option<String>,
    finalizing: Option<(String, machine_wire::SealedProviderAuth)>,
    installed: bool,
    challenge: Option<(String, String, Option<String>, u64)>,
    // A browser challenge belongs only to the line that sent the begin.
    awaiting_browser: Option<String>,
    google_submitted: Option<String>,
    unsupported_address: bool,
    query: Option<(String, ProfileCheck)>,
    cancel: Option<(String, String)>,
    reason: Option<(String, String)>,
    delivering: shared::Delivering,
}
pub(in crate::host) struct Login {
    records: Records,
    browser_change: tokio::sync::Mutex<()>,
    pub(super) allow_logout: bool,
    binding: Binding,
    package: Package,
    signer: Option<portable::SigningKey>,
    generation: AtomicU64,
    live: Mutex<Live>,
    /// As in `live`, which stays locked while a row is written.
    installed: AtomicBool,
    limits: Mutex<Option<limits::Reading>>,
    /// One sign-in serves this and other Machines.
    place: Option<shared::Place>,
}
fn nonce() -> Result<String> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| anyhow::anyhow!("randomness unavailable"))?;
    Ok(format!("control-{:032x}", u128::from_be_bytes(id)))
}
type SendFrame<'a> = dyn Fn(Out) -> bool + 'a;
fn command(value: serde_json::Value) -> Result<Out> {
    let MachineFrame::Command { command } = serde_json::from_value(value)? else {
        anyhow::bail!("invalid command")
    };
    Ok(command)
}
impl Login {
    pub fn open(a: &Account, db: Journal, scope: &str) -> Result<Self> {
        let package = Policy::load(&a.provider_policy)
            .and_then(|p| p.check(&a.provider_directory))
            .map_err(anyhow::Error::msg)?;
        let b = Binding::new(a);
        let r = &package.desired().release;
        if b.provider == "claude-deepseek" {
            ensure!(
                a.one_sign_in.is_some()
                    && b.method == "api-key"
                    && package.key_schemas()
                        == Some(["deepseek-api-key-v1", "claude-deepseek-gateway-v1"]),
                "only a shared DeepSeek gateway key is accepted"
            );
        }
        ensure!(
            (matches!(
                r.plugin_id.as_str(),
                "matrix-pi-anthropic"
                    | "matrix-pi-openai"
                    | "codex-deepseek"
                    | "deepseek-harness"
                    | "claude-deepseek"
                    | "grok"
                    | "codex"
                    | "antigravity"
            ) || protected::admits(&r.plugin_id))
                && r.plugin_id == b.provider
                && r.plugin_version == b.provider_version
                && r.artifact_digest == b.generation_digest
                && package.allows("start_worker")
                && package.allows("login"),
            "provider mismatch"
        );
        // Check the configured method before any operation can reserve a
        // generation. Constructing the descriptor performs no transport.
        let native = package
            .login("validation".into(), b.account_id.clone(), 1)
            .map_err(anyhow::Error::msg)?;
        let (frame, _) = native
            .begin(b.machine.clone(), b.fingerprint.clone())
            .map_err(anyhow::Error::msg)?;
        ensure!(
            matches!(command(frame)?, Out::BeginNativeLogin{spec,..} if spec.method==b.method),
            "wrong login method"
        );
        let signer = if matches!(b.method.as_str(), "api-key" | "xai-account") {
            ensure!(
                package.allows("service_login"),
                "service custody unavailable"
            );
            Some(portable::SigningKey::open(
                a.service_signer.clone().context("no signer")?,
            )?)
        } else {
            None
        };
        let records = Records::install(db, scope, &b.machine)?;
        let generation = AtomicU64::new(records.active(&b)?);
        Ok(Self {
            records,
            allow_logout: a.fresh(),
            browser_change: Default::default(),
            signer,
            package,
            binding: b,
            generation,
            live: Mutex::default(),
            installed: AtomicBool::default(),
            limits: Mutex::default(),
            place: None,
        })
    }
    pub fn store<'a>(db: Journal, logins: impl Iterator<Item = &'a Self>) -> Journal {
        Records::store(db, logins.map(|l| &l.records))
    }
    pub(super) fn automation_subscription(&self) -> bool {
        self.binding.automation_subscription()
    }
    pub fn installed(&self) -> bool {
        self.installed.load(Ordering::Acquire)
    }
    pub fn current(&self) -> Option<u64> {
        let n = self.generation.load(Ordering::Acquire);
        // A Machine may still report the previous sign-in until it confirms the new one.
        if self.shared().is_some_and(|s| {
            s.signed_out() || !s.fits() || s.begins(&self.binding.machine) > Some(n)
        }) {
            return None;
        }
        // What it had is wiped, although it has a place again.
        let gone = self.wiped_up_to();
        (n > gone).then_some(n)
    }
    fn active_package(&self, p: &PluginInventory) -> bool {
        let r = &self.package.desired().release;
        p.state == machine_wire::PluginInstallationState::Active
            && p.plugin_kind == r.plugin_kind
            && p.plugin_id == r.plugin_id
            && p.plugin_version == r.plugin_version
            && p.generation_digest == r.artifact_digest
            && p.contract_fingerprint == r.contract_fingerprint
    }
    // The Machine's legacy materialization field describes the default account only.
    fn image_package(&self, machine: &str, plugins: &[PluginInventory]) -> bool {
        let b = &self.binding;
        self.automation_subscription()
            && machine == b.machine
            && self.installed()
            && plugins.iter().any(|p| {
                self.active_package(p)
                    && p.plugin_kind == machine_wire::PluginKind::AgentProvider
                    && (!b.account_id.is_default()
                        || p.materialization_state
                            == machine_wire::ProviderMaterializationState::Current)
            })
    }
    /// Whether this is an account that draws on this Machine when it is signed in.
    pub(in crate::host) fn image_account(&self, machine: &str) -> bool {
        self.automation_subscription() && machine == self.binding.machine
    }
    /// The installed generation that could draw on this Machine for a session
    /// of another agent. Its own worker then launches with the newest sign-in.
    pub(in crate::host) fn image_target(
        &self,
        machine: &str,
        plugins: &[PluginInventory],
    ) -> Result<&str, &'static str> {
        if self.current().is_none()
            || (self.shared().is_some() && self.delivered_replica().is_none())
        {
            return Err("image_account_signed_out");
        }
        self.image_package(machine, plugins)
            .then_some(self.binding.generation_digest.as_str())
            .ok_or("unsupported_capability")
    }
    pub(in crate::host) fn image_ready(
        &self,
        machine: &str,
        launch: &machine_wire::StartSession,
        plugins: &[PluginInventory],
    ) -> bool {
        let b = &self.binding;
        if !self.image_package(machine, plugins)
            || launch.provider != b.provider
            || launch.provider_account_id != b.account_id
            || launch.provider_version != b.provider_version
            || launch.provider_generation_digest != b.generation_digest
        {
            return false;
        }
        let (Some(current), Some(pin)) = (self.current(), launch.provider_auth_generation) else {
            return false;
        };
        if self.shared().is_none() {
            return pin == current;
        }
        pin <= current
            && self.first(current).is_some_and(|first| first <= pin)
            && self.delivered_replica().is_some()
    }
    pub fn inventory(&self, plugins: &[PluginInventory]) {
        let mut live = self.live.lock().unwrap();
        let before = live.installed;
        live.installed = plugins.iter().any(|p| self.active_package(p));
        self.installed.store(live.installed, Ordering::Release);
        if let Some(place) = self.place.as_ref().filter(|_| live.installed && !before) {
            self.one_reconnected(place);
        }
    }
    pub fn disconnected(&self) {
        self.taken();
        let mut live = self.live.lock().unwrap();
        *live = Live::default();
        self.installed.store(false, Ordering::Release);
        drop(live);
        // A lost line ends the reading. It is never repeated on the next one.
        *self.limits.lock().unwrap() = None;
    }
    fn native(&self, row: &Row) -> Result<provider_plugins::Native> {
        let mut expected = self.binding.clone();
        expected.adopted = row.binding.adopted;
        ensure!(expected == row.binding, "provider changed during login");
        self.package
            .login(
                row.id.clone(),
                row.binding.account_id.clone(),
                row.generation,
            )
            .map_err(anyhow::Error::msg)
    }
    fn observe(&self, row: &Row, live: &mut Live, send: &SendFrame) -> Result<()> {
        if self.signer.is_some() {
            return Ok(());
        }
        let mut check = self
            .native(row)?
            .track(row.binding.machine.clone(), row.binding.fingerprint.clone())
            .map_err(anyhow::Error::msg)?;
        let id = nonce()?;
        let query = command(check.query(id.clone()).map_err(anyhow::Error::msg)?)?;
        if send(query) {
            live.query = Some((id, check))
        }
        Ok(())
    }
    pub fn reconnect(&self, send: &SendFrame) -> Result<()> {
        if let Some(place) = &self.place {
            self.one_reconnected(place);
            return Ok(());
        }
        let mut live = self.live.lock().unwrap();
        if let Some(row) = self.records.read(None)?.filter(Row::open) {
            self.observe(&row, &mut live, send)?;
        }
        Ok(())
    }
    pub(in crate::host) fn resetting(&self) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        let guard = self.browser_change.try_lock()?;
        ensure!(
            !self.records.read(None)?.is_some_and(|r| r.open()),
            "login pending"
        );
        // Keep an uncertain reset across cancellation, timeout and restart.
        self.records.browser_reset(true)?;
        Ok(guard)
    }
    pub(in crate::host) fn reset_confirmed(&self) -> Result<()> {
        self.records.browser_reset(false)
    }
    fn returned(&self, state: &ac::State, generation: u64) -> bool {
        protected::covers(&self.binding.provider)
            && state.returned(&ac::Login {
                machine: self.binding.machine.clone(),
                generation,
            })
    }
    fn begin(
        &self,
        adopt: Option<u64>,
        id: &str,
        who: &str,
        route: &Route,
        live: &mut Live,
        send: &SendFrame,
    ) -> Result<()> {
        ensure!(
            live.installed
                && !id.starts_with("control-")
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
            "unavailable login"
        );
        ensure!(!self.records.uncertain()?, "sign-out unconfirmed");
        let state = route
            .authority
            .state(&route.scope)
            .map_err(|_| anyhow::anyhow!("account unavailable"))?;
        ensure!(state.owner == ac::Owner::New, "account not open");
        // The Machine confirms the same sign-in anew. The receipt of the
        // handover before does not count for this one.
        let again = adopt.filter(|n| self.returned(&state, *n));
        if let Some(generation) = again {
            self.records.forget_returned(id, generation)?;
        }
        let floor = state.lost.max(
            state
                .logins
                .get(&self.binding.machine)
                .map_or(0, |l| l.generation - u64::from(again.is_some())),
        );
        if self.signer.is_some() {
            ensure!(
                adopt.is_none() && live.recipient.is_some(),
                "unavailable recipient"
            );
        }
        let row = self.records.reserve(id, who, &self.binding, floor, adopt)?;
        *live = Live {
            installed: true,
            recipient: live.recipient,
            line: live.line,
            ..Default::default()
        };
        if self.signer.is_some() {
            return self.start_portable(&row, live, send);
        }
        if adopt.is_some() {
            return self.observe(&row, live, send);
        }
        let (frame, _) = self
            .native(&row)?
            .begin(
                self.binding.machine.clone(),
                self.binding.fingerprint.clone(),
            )
            .map_err(anyhow::Error::msg)?;
        let begin = command(frame)?;
        if send(begin) {
            self.records.mark(&row, "sent")?;
            if self.google() || protected::admits(&self.binding.provider) {
                live.awaiting_browser = Some(row.id);
            }
        }
        Ok(())
    }
    pub fn google(&self) -> bool {
        self.binding.provider == "antigravity"
    }
    pub fn operate(
        &self,
        route: &Route,
        cmd: Command,
        who: &str,
        online: bool,
        send: &SendFrame,
    ) -> Result<Option<LoginView>> {
        let fresh = route.account.as_ref().is_some_and(|a| a.fresh());
        let _opening = if fresh && matches!(cmd, Command::BeginLogin(_)) {
            ensure!(
                route.account.as_ref().is_some_and(|a| !a.admitted),
                "close admission before sign-in"
            );
            Some(self.browser_change.try_lock()?)
        } else {
            None
        };
        if fresh {
            let state = route
                .authority
                .state(&route.scope)
                .map_err(|_| anyhow::anyhow!("no account"))?;
            ensure!(
                who.strip_prefix("person:").is_some_and(|s| !s.is_empty())
                    && route
                        .account
                        .as_ref()
                        .is_some_and(|a| protected::independent(a, &state))
                    && !matches!(cmd, Command::AdoptLogin(_)),
                "independent subscription required"
            );
        }
        // The existing login moves with its account. Another one is a separate
        // decision, never a repair of this handover.
        ensure!(
            fresh
                || !protected::covers(&self.binding.provider)
                || (self.binding.provider == "claude-deepseek"
                    && self.binding.method == "api-key"
                    && self.shared().is_some())
                || matches!(
                    cmd,
                    Command::AdoptLogin(_) | Command::LoginStatus(_) | Command::CancelLogin(_)
                ),
            "only the existing login"
        );
        if let Some(place) = &self.place {
            return self.one_operate(place, route, &cmd, who, online, send);
        }
        let mut live = self.live.lock().unwrap();
        if self.binding.method == "xai-account" {
            ensure!(
                who.strip_prefix("person:")
                    .is_some_and(|s| !s.trim().is_empty()),
                "person required"
            );
        }
        let adoption_only =
            self.google() && !who.strip_prefix("person:").is_some_and(|s| !s.is_empty());
        if adoption_only {
            ensure!(
                matches!(
                    cmd,
                    Command::AdoptLogin(_) | Command::LoginStatus(_) | Command::CancelLogin(_)
                ),
                "signed-in person required"
            );
        }
        let id = match &cmd {
            Command::Logout(q) => {
                ensure!(
                    online
                        && live.installed
                        && who.strip_prefix("person:").is_some_and(|p| !p.is_empty()),
                    "person required"
                );
                self.logout(route, q, send)?;
                return Ok(None);
            }
            Command::AdoptLogin(q) => {
                ensure!(
                    q.account_id == self.binding.account_id.as_str() && q.generation > 0,
                    "wrong account"
                );
                // A receipt and a sign-in of an earlier handover are over.
                let mut over = false;
                if protected::covers(&self.binding.provider) {
                    let state = route
                        .authority
                        .state(&route.scope)
                        .map_err(|_| anyhow::anyhow!("account unavailable"))?;
                    let account = route.account.as_ref().context("no placement")?;
                    ensure!(
                        protected::imported(account, &state).is_some_and(|it| {
                            it.generation == q.generation && it.request == q.request_id
                        }),
                        "not the imported login"
                    );
                    over = !state
                        .logins
                        .get(&self.binding.machine)
                        .is_some_and(|l| l.usable);
                }
                if let Some(row) = self
                    .records
                    .read(Some(&q.request_id))?
                    .filter(|row| row.open() || !over)
                {
                    ensure!(
                        row.binding.adopted && row.generation == q.generation && row.who == who,
                        "different adoption"
                    );
                    if online && row.open() {
                        self.observe(&row, &mut live, send)?
                    }
                } else {
                    ensure!(online, "Machine offline");
                    ensure!(over || self.current().is_none(), "login already present");
                    self.begin(
                        Some(q.generation),
                        &q.request_id,
                        who,
                        route,
                        &mut live,
                        send,
                    )?;
                }
                Some(q.request_id.as_str())
            }
            Command::BeginLogin(q) => {
                if let Some(previous) = self.records.read(Some(&q.operation))? {
                    ensure!(!previous.binding.adopted, "different operation");
                } else {
                    ensure!(online, "Machine offline");
                    self.begin(None, &q.operation, who, route, &mut live, send)?;
                }
                Some(q.operation.as_str())
            }
            Command::SubmitLoginCode(q) => Some(q.request_id.as_str()),
            Command::LoginStatus(q) => q.request_id.as_deref(),
            Command::CancelLogin(q) => Some(q.request_id.as_str()),
            _ => anyhow::bail!("unsupported login command"),
        };
        let Some(mut row) = self.records.read(id)? else {
            ensure!(id.is_none(), "unknown login");
            return Ok(None);
        };
        ensure!(row.who == who, "different requester");
        ensure!(
            !adoption_only || row.binding.adopted,
            "signed-in person required"
        );
        if let Command::SubmitLoginCode(q) = &cmd {
            ensure!(
                online
                    && live.installed
                    && (fresh
                        || row.binding.provider == "antigravity"
                        || row.binding.method == "api-key")
                    && live.cancel.is_none()
                    && view(&row, &mut live, now()).input_required == Some(true),
                "no active browser challenge"
            );
            self.native(&row)?;
            ensure!(
                route
                    .authority
                    .state(&route.scope)
                    .is_ok_and(|s| s.owner == ac::Owner::New),
                "account not open"
            );
            let code = q.code.trim();
            ensure!(
                q.code.len() <= 4096 && !code.is_empty() && !code.contains(['\r', '\n', '\0']),
                "invalid code"
            );
            // Consume before transport. Even an uncertain write is never repeated.
            live.challenge = None;
            if row.binding.method == "api-key" {
                self.apply_key(&row, &mut live, code, send)?;
                return Ok(Some(view(&row, &mut live, now())));
            }
            ensure!(
                send(Out::SubmitLoginCode {
                    request_id: row.id.clone(),
                    code: code.into()
                }),
                "submission unconfirmed"
            );
        }
        if row.open() && row.binding.method == "api-key" && matches!(cmd, Command::CancelLogin(_)) {
            self.records.mark(&row, "cancelled")?;
            live.challenge = None;
            live.applying = None;
            row.state = "cancelled".into();
        } else if row.open() && row.binding.adopted && matches!(cmd, Command::CancelLogin(_)) {
            self.records.cancel_adoption(&row)?;
            live.query = None;
            live.reason = None;
            row.state = "cancelled".into();
        } else if row.open() && online {
            match cmd {
                Command::LoginStatus(_) => {
                    let _ = self.observe(&row, &mut live, send);
                }
                Command::CancelLogin(_) => {
                    let key = nonce()?;
                    if send(Out::CancelLoginRequest {
                        request_id: key.clone(),
                        login_request_id: row.id.clone(),
                    }) {
                        live.cancel = Some((key, row.id.clone()));
                        live.awaiting_browser = None;
                        live.challenge = None;
                    }
                }
                _ => {}
            }
        }
        Ok(Some(view(&row, &mut live, now())))
    }
    #[cfg(test)]
    pub fn event(&self, route: &Route, event: &Event, raw: &str) -> Result<()> {
        self.receive(route, event, raw, &|_| false)
    }
    pub fn receive(&self, route: &Route, event: &Event, raw: &str, send: &SendFrame) -> Result<()> {
        if let Event::PluginInventory { plugins, .. } = event {
            self.inventory(plugins);
            return Ok(());
        }
        if let Event::NativeLogoutObserved {
            request_id,
            observation: Some(observation),
            busy: None,
        } = event
        {
            return self.confirm_logout(request_id, observation);
        }
        if !event.private_reply() || self.limits_event(route, event, send) {
            return Ok(());
        }
        if let Some(place) = &self.place {
            return self.one_event(place, route, event, raw, send);
        }
        let mut live = self.live.lock().unwrap();
        let Some(row) = self.records.read(None)?.filter(Row::open) else {
            return Ok(());
        };
        if self.signer.is_some() {
            if self.binding.method == "xai-account"
                && !matches!(event, Event::ProviderAuthReceipt { .. })
            {
                return self.device_event(&row, &mut live, event, raw, send);
            }
            return self.receipt(route, &row, &mut live, event);
        }
        if row.binding.adopted && !matches!(event, Event::NativeProfileObserved { .. }) {
            return Ok(());
        }
        match event {
            Event::LoginChallenge {
                request_id,
                provider,
                verification_url,
                input_required: true,
                secret_input: false,
                expires_at_ms,
                ..
            } if (provider == "antigravity" || protected::admits(provider))
                && provider == &row.binding.provider
                && request_id == &row.id
                && live.awaiting_browser.as_ref() == Some(request_id)
                && live.cancel.is_none() =>
            {
                // Keep the reason through profile polls without retaining the address.
                live.unsupported_address = !browser_address(provider, verification_url);
                if live.unsupported_address {
                    return Ok(());
                }
                live.awaiting_browser = None;
                live.challenge = Some((
                    row.id,
                    verification_url.clone(),
                    None,
                    (*expires_at_ms).max(0) as u64,
                ));
                return Ok(());
            }
            Event::LoginChallenge {
                request_id,
                provider,
                verification_url,
                user_code: Some(code),
                input_required: false,
                secret_input: false,
                expires_at_ms,
                ..
            } if request_id == &row.id
                && provider == "codex"
                && provider == &row.binding.provider
                && live.cancel.is_none()
                && matches!(
                    verification_url.as_str(),
                    "https://auth.openai.com/codex/device" | "https://auth.openai.com/device"
                )
                && (1..=64).contains(&code.len())
                && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
            {
                live.challenge = Some((
                    row.id,
                    verification_url.clone(),
                    Some(code.clone()),
                    (*expires_at_ms).max(0) as u64,
                ));
                return Ok(());
            }
            Event::CommandResult {
                request_id,
                accepted,
                ..
            } if live.cancel.as_ref() == Some(&(request_id.clone(), row.id.clone())) => {
                live.cancel = None;
                if !accepted {
                    live.reason = Some((row.id, "Cancellation unconfirmed".into()));
                    return Ok(());
                }
                self.records.mark(&row, "cancelled")?;
            }
            Event::CommandResult {
                request_id,
                accepted: false,
                detail,
                ..
            } if request_id == &row.id => {
                // The code acknowledgement reuses the begin ID. A refused code
                // cannot settle the login while its profile may still arrive.
                if (self.google() || protected::admits(&self.binding.provider))
                    && detail.as_deref() == Some("login request is not accepting a code")
                {
                    live.reason = Some((row.id, "Code refused. Check sign-in status.".into()));
                    return Ok(());
                }
                self.fail(&row, &mut live, detail.as_deref())?;
            }
            Event::LoginState {
                request_id,
                provider,
                state: AuthState::Pending,
                ..
            } if request_id == &row.id && provider == &row.binding.provider => {
                live.reason = Some((row.id, "Login pending".into()));
                return Ok(());
            }
            Event::NativeProfileObserved {
                request_id,
                profile: None,
            } if live.query.as_ref().is_some_and(|(id, _)| id == request_id) => {
                live.query = None;
                live.reason = Some((row.id, "Login unconfirmed".into()));
                return Ok(());
            }
            Event::LoginState {
                request_id,
                provider,
                state: AuthState::Error | AuthState::Expired,
                detail,
                ..
            } if request_id == &row.id && provider == &row.binding.provider => {
                self.fail(&row, &mut live, detail.as_deref())?;
            }
            Event::NativeProfileCompleted { .. }
            | Event::NativeProfileObserved {
                profile: Some(_), ..
            } => {
                let direct;
                let check = match event {
                    Event::NativeProfileObserved { request_id, .. } => {
                        &live
                            .query
                            .as_ref()
                            .filter(|(id, _)| id == request_id)
                            .context("stale observation")?
                            .1
                    }
                    _ => {
                        direct = self
                            .native(&row)?
                            .track(row.binding.machine.clone(), row.binding.fingerprint.clone())
                            .map_err(anyhow::Error::msg)?;
                        &direct
                    }
                };
                let state = route
                    .authority
                    .state(&route.scope)
                    .map_err(|_| anyhow::anyhow!("account unavailable"))?;
                let account = route.account.as_ref().context("no placement")?;
                let old = protected::imported(account, &state).filter(|_| row.binding.adopted);
                // The package of the sign-in is the one the export names. Later
                // packages keep the sign-in, its receipt keeps the old name.
                let identity = check
                    .evidence(
                        &route.machine,
                        raw.as_bytes(),
                        old.map(|it| (it.version.as_str(), it.package.as_str())),
                    )
                    .map_err(anyhow::Error::msg)?;
                let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&identity)?));
                ensure!(
                    !protected::covers(&row.binding.provider)
                        || (!account.admitted
                            && !row.binding.adopted
                            && protected::independent(account, &state))
                        || old.is_some_and(|it| it.identity == hash),
                    "another identity"
                );
                if let Err(error) = self.records.complete(&route.authority, &row, hash) {
                    if !error.is::<records::IdentityConflict>() {
                        return Err(error);
                    }
                    self.records.mark(&row, "failed")?;
                    live.reason = Some((row.id, error.to_string()));
                    live.challenge = None;
                    live.awaiting_browser = None;
                    live.query = None;
                    live.cancel = None;
                    return Ok(());
                }
                #[cfg(test)]
                tests::cut("recorded");
                // logged_in clears the previous admission. Startup reapplies the
                // same explicit host policy after a cut between these commits.
                let admitted = route.account.as_ref().context("no placement")?.admitted;
                route
                    .authority
                    .admission(&route.scope, Some(admitted))
                    .map_err(|_| anyhow::anyhow!("admission unavailable"))?;
                self.generation.store(row.generation, Ordering::Release);
            }
            _ => return Ok(()),
        }
        live.challenge = None;
        live.query = None;
        live.cancel = None;
        Ok(())
    }
    fn fail(&self, row: &Row, live: &mut Live, detail: Option<&str>) -> Result<()> {
        self.records.mark(row, "failed")?;
        live.reason = Some((row.id.clone(), known_reason(detail).into()));
        Ok(())
    }
}
/// Only known static Machine reasons may be reflected in a response.
fn known_reason(detail: Option<&str>) -> &str {
    detail
        .filter(|s| {
            matches!(
                *s,
                "native account required"
                    | "native profile generation already reserved"
                    | "native login process launch refused"
                    | "login request is inactive or cleanup remains unconfirmed"
            )
        })
        .unwrap_or("Machine login failed")
}
fn google_address(url: &str) -> bool {
    browser_address("antigravity", url)
}
fn browser_address(provider: &str, url: &str) -> bool {
    let addresses: &[&str] = match provider {
        "antigravity" => &[
            "https://accounts.google.com/o/oauth2/v2/auth?",
            "https://accounts.google.com/o/oauth2/auth?",
        ],
        "claude-code" => &["https://claude.ai/oauth/authorize?"],
        _ => return false,
    };
    url.len() <= 8192
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'#' | b'\\'))
        && addresses.iter().any(|prefix| {
            url.strip_prefix(prefix)
                .is_some_and(|query| !query.is_empty())
        })
}

fn view(row: &Row, live: &mut Live, time: u64) -> LoginView {
    let mut v = LoginView {
        request_id: row.id.clone(),
        state: row.state.clone(),
        generation: row.generation,
        detail: None,
        verification_url: None,
        user_code: None,
        input_required: None,
        expires_at_ms: 0,
    };
    if let Some((id, reason)) = &live.reason
        && id == &row.id
    {
        v.detail = Some(reason.clone())
    }
    if row.open() {
        if live.unsupported_address && live.awaiting_browser.as_ref() == Some(&row.id) {
            v.detail = Some(
                if protected::admits(&row.binding.provider) {
                    "Unrecognized Claude sign-in address. Cancel this sign-in."
                } else {
                    "Unrecognized Google sign-in address. Cancel this sign-in."
                }
                .into(),
            );
        }
        let limit = row.created.saturating_add(900_000);
        if let Some((id, url, code, end)) = &live.challenge
            && id == &row.id
            && time >= row.created
            && time < limit.min(*end)
        {
            v.verification_url = Some(url.clone());
            v.user_code = code.clone();
            v.input_required = Some(code.is_none());
            v.expires_at_ms = limit.min(*end);
        } else {
            live.challenge = None;
            v.detail.get_or_insert_with(|| {
                if time >= limit {
                    "Login expired, completion unconfirmed".into()
                } else {
                    "Login unconfirmed".into()
                }
            });
        }
    }
    v
}

// The Machine owns the native profile. Revoke admission before dispatch and
// keep the uncertain outcome across a cut. Never stop a worker to sign out.
impl Login {
    pub(super) fn can_logout(&self) -> Result<bool> {
        Ok(self.allow_logout
            && self
                .records
                .read(None)?
                .is_some_and(|r| r.state == "completed" && r.binding == self.binding))
    }
    pub(super) fn status(&self) -> Result<(bool, bool, bool)> {
        if let Some(place) = &self.place {
            return self.one_status(place);
        }
        let live = self.live.lock().unwrap();
        Ok((
            live.installed,
            self.records.read(None)?.is_some_and(|r| r.open()),
            self.records.uncertain()?,
        ))
    }
    fn logout(
        &self,
        route: &Route,
        q: &crate::account_contract::Logout,
        send: &SendFrame,
    ) -> Result<()> {
        ensure!(
            self.allow_logout
                && (self.binding.provider == "codex"
                    || route.subscription_id() == Some(&self.binding.account_id))
                && Some(q.generation) == self.current(),
            "unavailable"
        );
        let row = self.records.read(None)?.context("missing profile")?;
        ensure!(
            row.state == "completed"
                && row.generation == q.generation
                && row.binding == self.binding,
            "profile changed"
        );
        let state = || {
            route
                .authority
                .state(&route.scope)
                .map_err(|_| anyhow::anyhow!("account unavailable"))
        };
        let idle = |s: &ac::State| {
            s.sessions.values().all(|v| {
                v.start.is_none() && v.turn.is_none() && v.aside.is_none() && v.more.is_none()
            })
        };
        let before = state()?;
        ensure!(
            before.owner == ac::Owner::New
                && idle(&before)
                && before
                    .logins
                    .get(&route.machine)
                    .is_some_and(|l| l.usable && l.generation == q.generation),
            "account unavailable"
        );
        self.records.reserve_logout(q.generation, &q.operation)?;
        ensure!(
            matches!(
                route.authority.logged_out(&route.scope, &route.machine),
                Ok(ac::Answer::Done)
            ) && idle(&state()?),
            "sign-out unconfirmed"
        );
        self.generation.store(0, Ordering::Release);
        let logout = machine_wire::NativeLogoutRequest {
            account_id: self.binding.account_id.clone(),
            provider_id: self.binding.provider.clone(),
            generation: q.generation,
            login_request_id: row.id,
            operation_id: q.operation.clone(),
        };
        ensure!(
            send(Out::NativeLogout {
                request_id: q.operation.clone(),
                logout
            }),
            "unconfirmed"
        );
        Ok(())
    }
    fn confirm_logout(
        &self,
        id: &str,
        answer: &machine_wire::NativeLogoutObservation,
    ) -> Result<()> {
        let q = &answer.request;
        if q.account_id == self.binding.account_id
            && q.provider_id == self.binding.provider
            && q.operation_id == id
            && answer.succeeded == Some(true)
            && answer.process_trees_exited
            && answer.profile_cleaned
            && self.records.read(None)?.is_some_and(|r| {
                r.id == q.login_request_id
                    && r.generation == q.generation
                    && r.binding == self.binding
            })
        {
            self.records.confirm_logout(q.generation, id)?;
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "login/tests.rs"]
mod tests;

// The existing context meter is owned by the provider's compaction
// presentation. Project only public drawing data from the checked package.
// No runtime, credential methods, settings, reducers or effects cross over.
impl Login {
    /// What the page needs to draw the context meter and Compact for one provider.
    pub(super) fn context_display(&self, provider: &str) -> Option<serde_json::Value> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let desired = self.package.desired();
        let r = &desired.release;
        if r.plugin_id != provider {
            return None;
        }
        let bytes = STANDARD.decode(&desired.package_base64).ok()?;
        shown(
            provider,
            &r.plugin_version,
            &r.publisher,
            &r.package_digest,
            &serde_json::from_slice(&bytes).ok()?,
        )
    }
}

fn shown(
    id: &str,
    version: &str,
    publisher: &str,
    digest: &str,
    package: &serde_json::Value,
) -> Option<serde_json::Value> {
    let provider = &package["payload"]["contract"];
    let m = &provider["manifest"];
    if provider["package_schema"] != 2
        || m["id"] != id
        || m["version"] != version
        || m["publisher"] != publisher
        || m["host"]["conversation_compaction"]["fallback_command"] != "compact"
    {
        return None;
    }
    let display = serde_json::json!({
        "version":version,"publisher":publisher,"package_digest":digest,
        "contract_fingerprint":provider["contract_fingerprint"],"sdk_version":m["sdk_version"],
        "display":m["display"],"assets":m["ui"]["assets"],"schema":m["ui"]["schema_version"],
        "compatibility":m["compatibility"]
    });
    (serde_json::to_vec(&display).ok()?.len() <= 32768).then_some(display)
}

impl Login {
    /// The host bundle is already checked against the operator-pinned release.
    pub(super) fn translates(&self) -> bool {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let desired = self.package.desired();
        let Some(bytes) = desired
            .host_bundle_base64
            .as_ref()
            .and_then(|text| STANDARD.decode(text).ok())
        else {
            return false;
        };
        let Ok(host) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return false;
        };
        let release = &desired.release;
        if host["schema"] != "dravengarden.cowboy.plugin-hostbundle/v1"
            || host["plugin_id"] != "codex"
            || host["plugin_version"] != release.plugin_version
            || host["package_digest"] != release.package_digest
        {
            return false;
        }
        let Some(declaration) = host["files"]["collector/portable-account.json"]
            .as_str()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        else {
            return false;
        };
        declaration["schema"] == 1
            && declaration["token_refresh"] == "request"
            && matches!(
                declaration["token_refresh_guard"].as_str(),
                Some("refresh_endpoint_refused" | "cli_not_started")
            )
            && declaration["translation"] == "ephemeral_turn"
            && declaration["translation_isolation"] == "codex_cage_v1"
    }
}
