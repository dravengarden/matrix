//! Only a verified profile can open the start gate. A missing answer to any
//! write is recoverable by observation, never by another automatic begin.
#[path = "login/records.rs"]
mod records;
use super::{Account, Authority, Route, ac, now, protected};
use crate::account_client::generated::{AccountCommand as Command, LoginView};
use anyhow::{Context, Result, ensure};
use ledger::Journal;
use machine_wire::{
    AuthState, MachineCommand as Out, MachineEvent as Event, MachineFrame, PluginInventory,
};
use provider_plugins::{Package, Policy, ProfileCheck};
use records::{Binding, Records, Row};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

#[derive(Default)]
struct Live {
    installed: bool,
    challenge: Option<(String, String, Option<String>, u64)>,
    // A browser challenge belongs only to the line that sent the begin.
    awaiting_browser: Option<String>,
    unsupported_address: bool,
    query: Option<(String, ProfileCheck)>,
    cancel: Option<(String, String)>,
    reason: Option<(String, String)>,
}
pub(in crate::host) struct Login {
    records: Records,
    binding: Binding,
    package: Package,
    generation: AtomicU64,
    live: Mutex<Live>,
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
        ensure!(
            (matches!(r.plugin_id.as_str(), "codex" | "antigravity")
                || protected::admits(&r.plugin_id))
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
        let records = Records::install(db, scope, &b.machine)?;
        let generation = AtomicU64::new(records.current(&b)?);
        Ok(Self {
            records,
            package,
            binding: b,
            generation,
            live: Mutex::default(),
        })
    }
    pub fn store<'a>(db: Journal, logins: impl Iterator<Item = &'a Self>) -> Journal {
        Records::store(db, logins.map(|l| &l.records))
    }
    pub fn current(&self) -> Option<u64> {
        let n = self.generation.load(Ordering::Acquire);
        (n != 0).then_some(n)
    }
    pub fn inventory(&self, plugins: &[PluginInventory]) {
        let r = &self.package.desired().release;
        let mut live = self.live.lock().unwrap();
        live.installed = plugins.iter().any(|p| {
            p.state == machine_wire::PluginInstallationState::Active
                && p.plugin_kind == r.plugin_kind
                && p.plugin_id == r.plugin_id
                && p.plugin_version == r.plugin_version
                && p.generation_digest == r.artifact_digest
                && p.contract_fingerprint == r.contract_fingerprint
        });
    }
    pub fn disconnected(&self) {
        *self.live.lock().unwrap() = Live::default()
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
        let mut live = self.live.lock().unwrap();
        if let Some(row) = self.records.read(None)?.filter(Row::open) {
            self.observe(&row, &mut live, send)?;
        }
        Ok(())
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
        let state = route
            .authority
            .state(&route.scope)
            .map_err(|_| anyhow::anyhow!("account unavailable"))?;
        ensure!(state.owner == ac::Owner::New, "account not open");
        let mut floor = state.lost.max(
            state
                .logins
                .get(&self.binding.machine)
                .map_or(0, |l| l.generation),
        );
        if adopt.is_some_and(|n| self.returned(&state, n)) {
            // The Machine confirms the same sign-in anew. The receipt of the
            // handover before does not count for this one.
            floor -= 1;
            self.records.forget_returned(id, floor + 1)?;
        }
        let row = self.records.reserve(id, who, &self.binding, floor, adopt)?;
        *live = Live {
            installed: true,
            ..Default::default()
        };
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
            if self.google() {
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
        // The existing login moves with its account. Another one is a separate
        // decision, never a repair of this handover.
        ensure!(
            !protected::covers(&self.binding.provider)
                || matches!(
                    cmd,
                    Command::AdoptLogin(_) | Command::LoginStatus(_) | Command::CancelLogin(_)
                ),
            "only the existing login"
        );
        let mut live = self.live.lock().unwrap();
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
            Command::AdoptLogin(q) => {
                ensure!(
                    q.account_id == self.binding.account_id.as_str() && q.generation > 0,
                    "wrong account"
                );
                // A receipt and a sign-in of an earlier handover are over.
                let (mut again, mut present) = (false, self.current().is_some());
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
                    again = self.returned(&state, q.generation);
                    present &= state
                        .logins
                        .get(&self.binding.machine)
                        .is_some_and(|l| l.usable);
                }
                if let Some(row) = self
                    .records
                    .read(Some(&q.request_id))?
                    .filter(|row| row.open() || !again)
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
                    ensure!(!present, "login already present");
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
                    && row.binding.provider == "antigravity"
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
            ensure!(
                send(Out::SubmitLoginCode {
                    request_id: row.id.clone(),
                    code: code.into()
                }),
                "submission unconfirmed"
            );
        }
        if row.open() && row.binding.adopted && matches!(cmd, Command::CancelLogin(_)) {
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
    pub fn event(&self, route: &Route, event: &Event, raw: &str) -> Result<()> {
        if let Event::PluginInventory { plugins, .. } = event {
            self.inventory(plugins);
            return Ok(());
        }
        if !event.private_reply() {
            return Ok(());
        }
        let mut live = self.live.lock().unwrap();
        let Some(row) = self.records.read(None)?.filter(Row::open) else {
            return Ok(());
        };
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
            } if provider == "antigravity"
                && provider == &row.binding.provider
                && request_id == &row.id
                && live.awaiting_browser.as_ref() == Some(request_id)
                && live.cancel.is_none() =>
            {
                // Keep the reason through profile polls without retaining the address.
                live.unsupported_address = !google_address(verification_url);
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
                if self.google()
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
                        || old.is_some_and(|it| it.identity == hash),
                    "another identity"
                );
                self.records.complete(&route.authority, &row, hash)?;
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
        // Only known static Machine reasons may be reflected in a response.
        let message = detail
            .filter(|s| {
                matches!(
                    *s,
                    "native account required"
                        | "native profile generation already reserved"
                        | "native login process launch refused"
                        | "login request is inactive or cleanup remains unconfirmed"
                )
            })
            .unwrap_or("Machine login failed");
        live.reason = Some((row.id.clone(), message.into()));
        Ok(())
    }
}
fn google_address(url: &str) -> bool {
    url.len() <= 8192
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'#' | b'\\'))
        && [
            "https://accounts.google.com/o/oauth2/v2/auth?",
            "https://accounts.google.com/o/oauth2/auth?",
        ]
        .iter()
        .any(|prefix| {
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
            v.detail = Some("Unrecognized Google sign-in address. Cancel this sign-in.".into());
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

#[cfg(test)]
#[path = "login/tests.rs"]
mod tests;
