//! One sign-in for every Machine of an account, as the named accounts of the
//! first Matrix had it. The vault of the service owns the credential. Each
//! Machine gets it sealed for itself, and whatever its program refreshes comes
//! back: the first one wins, every other Machine gets the winner.
//!
//! Three numbers, never mixed up. The vault counts every credential. A place
//! remembers the first one it got after a sign-in: sessions started there are
//! pinned to it for good, because their Machine finds the newest credential
//! through it. The authority keeps the login it began with until that login is
//! lost, so a refresh or a further sign-in ends no session.
use super::*;
use account_vault::{Account as Vaulted, Bundle, Contract, Refresh, State};
use base64::{Engine, engine::general_purpose::STANDARD};
use machine_wire::{NativeIdentity, ProviderMaterializationState as Files, ProviderReplicaState};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// Device identity and the portable credential are separate package methods.
fn native(provider: &str) -> Option<&'static str> {
    match provider {
        "codex" => Some(NATIVE),
        "grok" => Some("xai-subscription"),
        _ => None,
    }
}
fn address(provider: &str, url: &str, code: &str) -> Option<String> {
    let grok = "https://accounts.x.ai/oauth2/device";
    match provider {
        "codex" if ADDRESSES.contains(&url) => Some(url.into()),
        "grok" if url == grok || url == format!("{grok}?user_code={code}") => Some(grok.into()),
        _ => None,
    }
}
const NATIVE: &str = "chatgpt-subscription";
const PORTABLE: &str = "chatgpt";
const VALUE: &str = "auth_json";
const ADDRESSES: [&str; 2] = [
    "https://auth.openai.com/codex/device",
    "https://auth.openai.com/device",
];

const TICK: Duration = Duration::from_secs(10);
/// An answer that did not come in this time does not come any more.
const ANSWER: Duration = Duration::from_secs(60);
const DELAYS: [u64; 6] = [5, 15, 60, 300, 900, 3600];

/// Machines whose last delivery failed: the generation, how often, and when to
/// try again. A newer generation or a new connection is tried at once.
#[derive(Default)]
struct Backoff(BTreeMap<String, (u64, usize, Instant)>);
impl Backoff {
    fn due(&self, machine: &str, generation: u64, now: Instant) -> bool {
        self.0
            .get(machine)
            .is_none_or(|(failed, _, next)| *failed != generation || now >= *next)
    }
    fn failed(&mut self, machine: &str, generation: u64, now: Instant) {
        let before = self.0.get(machine).filter(|(n, ..)| *n == generation);
        let times = before.map_or(1, |(_, times, _)| times + 1);
        let delay = Duration::from_secs(DELAYS[(times - 1).min(DELAYS.len() - 1)]);
        self.0
            .insert(machine.into(), (generation, times, now + delay));
    }
    fn forget(&mut self, machine: &str) {
        self.0.remove(machine);
    }
}

/// What the places of one account have in common.
pub(in crate::host) struct Shared {
    /// The scope of the place where a person signs in.
    pub scope: String,
    vault: Option<Arc<Vaulted>>,
    contract: Contract,
    signer: portable::SigningKey,
    sign_ins: Records,
    backoff: Mutex<Backoff>,
    changed: tokio::sync::Notify,
}

/// This place of the account.
pub(super) struct Place {
    shared: Arc<Shared>,
    /// The first credential of each sign-in that its Machine confirmed.
    first: Records,
}

#[derive(Default)]
pub(super) struct Delivering {
    apply: Option<(String, u64, Instant)>,
    cleanup: Option<(String, Instant)>,
}

fn sealed_for(recipient: &[u8; 32]) -> String {
    format!("{:x}", Sha256::digest(STANDARD.encode(recipient)))
}
fn hash(identity: &NativeIdentity) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(identity)?)
    ))
}

impl Shared {
    /// `login` is the place where a person signs in. Without its vault the
    /// account keeps what its Machines already have, and takes no sign-in.
    pub fn open(
        login: &Login,
        a: &Account,
        db: Journal,
        scope: &str,
        vault: Option<&account_vault::Vault>,
    ) -> Result<Self> {
        let b = &login.binding;
        ensure!(
            matches!(
                (b.provider.as_str(), b.method.as_str()),
                ("codex", NATIVE)
                    | ("grok", "xai-account")
                    | ("matrix-pi-openai", "api-key")
                    | ("deepseek-harness", "api-key")
                    | ("claude-deepseek", "api-key")
                    | ("codex-deepseek", "api-key")
            ) && login.package.allows("service_login"),
            "no portable sign-in"
        );
        let [portable_schema, projection_schema, fingerprint] = if b.method == "api-key" {
            let [schema, projection] = login.package.key_schemas().context("no key contract")?;
            ensure!(
                if b.provider == "matrix-pi-openai" {
                    schema == "openai-api-key-v1" && projection == format!("{}-env-v1", b.provider)
                } else {
                    schema == "deepseek-api-key-v1"
                        && projection == format!("{}-gateway-v1", b.provider)
                },
                "wrong key contract"
            );
            [
                schema.to_owned(),
                projection.to_owned(),
                b.fingerprint.clone(),
            ]
        } else {
            login
                .package
                .portable()
                .context("no portable contract")?
                .map(str::to_owned)
        };
        let account = vault.and_then(|v| v.account(&b.account_id).ok());
        if account.is_none() {
            eprintln!("Account vault unavailable, no sign-in or refresh is kept");
        }
        Ok(Self {
            scope: scope.into(),
            vault: account,
            contract: Contract {
                provider: b.provider.clone(),
                fingerprint,
                portable_schema,
                projection_schema,
                method: if b.provider == "codex" {
                    PORTABLE.into()
                } else {
                    b.method.clone()
                },
                values: BTreeSet::from([if b.method == "api-key" {
                    "api_key"
                } else {
                    VALUE
                }
                .into()]),
            },
            signer: portable::SigningKey::open(a.service_signer.clone().context("no signer")?)?,
            sign_ins: Records::install(db, &format!("one:{scope}"), &b.machine)?,
            backoff: Mutex::default(),
            changed: tokio::sync::Notify::new(),
        })
    }
    fn vault(&self) -> Result<&Vaulted> {
        self.vault.as_deref().context("account vault unavailable")
    }
    /// Something is to be delivered, or the time for another try has come.
    pub async fn due(&self) {
        tokio::select! {
            () = self.changed.notified() => {}
            () = tokio::time::sleep(TICK) => {}
        }
    }
    fn failed(&self, machine: &str, generation: u64) {
        self.backoff
            .lock()
            .unwrap()
            .failed(machine, generation, Instant::now());
        eprintln!("Credential {generation} not confirmed by {machine}, tried again later");
    }
    fn deliver_again(&self, machine: &str) {
        self.backoff.lock().unwrap().forget(machine);
        self.changed.notify_one();
    }
}

impl Login {
    pub(in crate::host) fn join(
        &mut self,
        shared: Arc<Shared>,
        db: Journal,
        scope: &str,
    ) -> Result<()> {
        let first = Records::install(db, &format!("at:{scope}"), &self.binding.machine)?;
        if let Some(row) = first.read(None)? {
            self.generation.store(row.generation, Ordering::Release);
        }
        self.place = Some(Place { shared, first });
        Ok(())
    }
    pub(in crate::host) fn shared(&self) -> Option<&Arc<Shared>> {
        self.place.as_ref().map(|p| &p.shared)
    }
    /// The place where a person signs in stands for the whole account.
    pub(in crate::host) fn stands_for(&self) -> Option<&str> {
        self.shared().map(|s| s.scope.as_str())
    }
    pub(in crate::host) fn has_account(
        &self,
        provider: &str,
        id: &machine_wire::ProviderAccountId,
    ) -> bool {
        self.place.is_some() && self.binding.provider == provider && self.binding.account_id == *id
    }

    fn signs_in(&self, place: &Place, route: &Route) -> bool {
        route.scope == place.shared.scope
    }

    pub(super) fn one_status(&self, place: &Place) -> Result<(bool, bool, bool)> {
        Ok((
            self.live.lock().unwrap().installed,
            place.shared.sign_ins.read(None)?.is_some_and(|r| r.open()),
            false,
        ))
    }

    pub(super) fn one_operate(
        &self,
        place: &Place,
        route: &Route,
        cmd: &Command,
        who: &str,
        online: bool,
        send: &SendFrame,
    ) -> Result<Option<LoginView>> {
        ensure!(
            (who == "local" && self.binding.method == "api-key")
                || who
                    .strip_prefix("person:")
                    .is_some_and(|s| !s.trim().is_empty()),
            "person required"
        );
        ensure!(self.signs_in(place, route), "sign in at the account");
        let records = &place.shared.sign_ins;
        let mut live = self.live.lock().unwrap();
        let id = match cmd {
            Command::BeginLogin(q) => {
                if records.read(Some(&q.operation))?.is_none() {
                    ensure!(online, "Machine offline");
                    self.one_begin(place, route, &q.operation, who, &mut live, send)?;
                }
                Some(q.operation.as_str())
            }
            Command::SubmitLoginCode(q) if self.binding.method == "api-key" => {
                Some(q.request_id.as_str())
            }
            Command::LoginStatus(q) => q.request_id.as_deref(),
            Command::CancelLogin(q) => Some(q.request_id.as_str()),
            _ => anyhow::bail!("unsupported login command"),
        };
        let Some(mut row) = records.read(id)? else {
            ensure!(id.is_none(), "unknown login");
            return Ok(None);
        };
        ensure!(row.who == who, "different requester");
        if let Command::SubmitLoginCode(q) = cmd {
            ensure!(
                online
                    && live.installed
                    && row.binding == self.binding
                    && live.cancel.is_none()
                    && view(&row, &mut live, now()).input_required == Some(true)
                    && authority_state(route)?.owner == ac::Owner::New,
                "no active browser challenge"
            );
            let key = q.code.trim();
            ensure!(
                q.code.len() <= 4096
                    && !key.is_empty()
                    && !q.code.contains(['\r', '\n', '\0'])
                    && key.bytes().all(|b| b.is_ascii_graphic()),
                "invalid secret"
            );
            live.challenge = None;
            let shared = &place.shared;
            let bundle = Bundle {
                portable_schema: shared.contract.portable_schema.clone(),
                method_id: "api-key".into(),
                values: BTreeMap::from([("api_key".into(), STANDARD.encode(key))]),
            };
            let identity = format!("{:x}", Sha256::digest(row.id.as_bytes()));
            records.finish(&row, &identity)?;
            if let Err(e) =
                shared
                    .vault()?
                    .commit(&shared.contract, &bundle, None, row.generation - 1)
            {
                records.fail(&row)?;
                return Err(e);
            }
            shared.changed.notify_one();
            row.state = "completed".into();
        }
        if matches!(cmd, Command::CancelLogin(_)) && row.open() {
            // Only the line that began it can still complete it.
            let begun = live.device.as_ref() == Some(&row.id);
            let key = nonce()?;
            let sent = online
                && send(Out::CancelLoginRequest {
                    request_id: key.clone(),
                    login_request_id: row.id.clone(),
                });
            if !begun {
                records.mark(&row, "cancelled")?;
                row.state = "cancelled".into();
            } else if sent {
                live.cancel = Some((key, row.id.clone()));
                live.challenge = None;
            }
        }
        Ok(Some(view(&row, &mut live, now())))
    }

    fn one_begin(
        &self,
        place: &Place,
        route: &Route,
        id: &str,
        who: &str,
        live: &mut Live,
        send: &SendFrame,
    ) -> Result<()> {
        let shared = &place.shared;
        ensure!(
            live.installed
                && live.recipient.is_some()
                && !id.starts_with("control-")
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c)),
            "unavailable login"
        );
        let vault = shared.vault()?;
        let state = authority_state(route)?;
        ensure!(state.owner == ac::Owner::New, "account not open");
        // Above every number that a native sign-in of this account ever had,
        // on any Machine. So one number never names two credentials.
        let floor = state
            .logins
            .values()
            .map(|l| l.generation)
            .chain(self.records.read(None)?.map(|r| r.generation))
            .chain(vault.status(&self.binding.provider).map(|s| s.generation))
            .fold(state.lost, u64::max);
        let row = shared
            .sign_ins
            .reserve(id, who, &self.binding, floor, None)?;
        *live = Live {
            installed: true,
            recipient: live.recipient,
            line: live.line,
            delivering: std::mem::take(&mut live.delivering),
            ..Default::default()
        };
        if self.binding.method == "api-key" {
            live.challenge = Some((
                row.id.clone(),
                if self.binding.provider == "matrix-pi-openai" {
                    "https://platform.openai.com/api-keys"
                } else {
                    "https://platform.deepseek.com/api_keys"
                }
                .into(),
                None,
                row.created.saturating_add(900000),
            ));
            return shared.sign_ins.mark(&row, "sent");
        }
        let (mut begin, _) = self.pending(&row, live)?;
        if let Out::BeginLogin { auth_method, .. } = &mut begin {
            *auth_method = Some(
                native(&self.binding.provider)
                    .context("unsupported subscription")?
                    .into(),
            );
        }
        ensure!(
            matches!(&begin, Out::BeginLogin { auth_method: Some(m), .. } if Some(m.as_str()) == native(&self.binding.provider)),
            "unexpected login command"
        );
        if send(begin) {
            live.device = Some(row.id.clone());
            shared.sign_ins.mark(&row, "sent")?;
        }
        Ok(())
    }

    pub(super) fn one_event(
        &self,
        place: &Place,
        route: &Route,
        event: &Event,
        raw: &str,
        send: &SendFrame,
    ) -> Result<()> {
        let shared = &place.shared;
        let mut live = self.live.lock().unwrap();
        match event {
            Event::ProviderAuthRefreshCandidate { .. } => return self.refreshed(shared, raw),
            Event::ProviderAuthReceipt { .. } => {
                return self.delivered(place, route, &mut live, event);
            }
            Event::CommandResult {
                request_id,
                accepted: false,
                ..
            } if live
                .delivering
                .apply
                .as_ref()
                .is_some_and(|(id, ..)| id == request_id) =>
            {
                if let Some((_, generation, _)) = live.delivering.apply.take() {
                    shared.failed(&self.binding.machine, generation);
                }
                return Ok(());
            }
            Event::CommandResult { request_id, .. }
                if live
                    .delivering
                    .cleanup
                    .as_ref()
                    .is_some_and(|(id, _)| id == request_id) =>
            {
                live.delivering.cleanup = None;
                shared.changed.notify_one();
                return Ok(());
            }
            _ => {}
        }
        if !self.signs_in(place, route) {
            return Ok(());
        }
        let Some(row) = shared.sign_ins.read(None)?.filter(Row::open) else {
            return Ok(());
        };
        let active = live.device.as_ref() == Some(&row.id);
        match event {
            Event::CommandResult {
                request_id,
                accepted,
                ..
            } if live.cancel.as_ref() == Some(&(request_id.clone(), row.id.clone())) => {
                live.cancel = None;
                if *accepted {
                    live.device = None;
                    shared.sign_ins.mark(&row, "cancelled")?;
                } else {
                    live.reason = Some((row.id, "Cancellation unconfirmed".into()));
                }
            }
            Event::CommandResult {
                request_id,
                accepted: false,
                detail,
                ..
            } if active && request_id == &row.id => {
                self.one_failed(shared, &row, &mut live, detail.as_deref())?;
            }
            Event::LoginState {
                request_id,
                provider,
                state: AuthState::Error | AuthState::Expired,
                detail,
                ..
            } if active && request_id == &row.id && provider == &self.binding.provider => {
                self.one_failed(shared, &row, &mut live, detail.as_deref())?;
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
            } if active
                && request_id == &row.id
                && provider == &self.binding.provider
                && live.cancel.is_none()
                && (1..=64).contains(&code.len())
                && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
            {
                live.challenge = Some((
                    row.id,
                    address(provider, verification_url, code)
                        .context("unexpected device address")?,
                    Some(code.clone()),
                    (*expires_at_ms).max(0) as u64,
                ));
            }
            Event::ServiceAuthCandidate { request_id, .. }
                if active && request_id == &row.id && live.cancel.is_none() =>
            {
                live.device = None;
                live.challenge = None;
                let kept = self.signed_in(shared, &row, raw);
                // The credential stays nowhere outside the vault, also when
                // the vault refused it.
                let id = nonce()?;
                if send(Out::FinalizeProviderAuthCandidate {
                    request_id: id.clone(),
                    provider_id: self.binding.provider.clone(),
                    account_id: self.binding.account_id.clone(),
                    auth_method: native(&self.binding.provider)
                        .context("unsupported subscription")?
                        .into(),
                    candidate_request_id: row.id.clone(),
                }) {
                    live.delivering.cleanup = Some((id, Instant::now()));
                }
                match kept {
                    Ok(()) => shared.changed.notify_one(),
                    Err(error) => {
                        shared.sign_ins.fail(&row)?;
                        let reason = if error.is::<OtherIdentity>() {
                            "Another ChatGPT account. Sign in with the one used before."
                        } else {
                            "The sign-in was not kept. Sign in again."
                        };
                        live.reason = Some((row.id, reason.into()));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn one_failed(
        &self,
        shared: &Shared,
        row: &Row,
        live: &mut Live,
        detail: Option<&str>,
    ) -> Result<()> {
        shared.sign_ins.mark(row, "failed")?;
        live.device = None;
        live.challenge = None;
        live.reason = Some((row.id.clone(), known_reason(detail).into()));
        Ok(())
    }

    /// The whole sign-in, from a candidate of the request that is open on this
    /// line. Its record comes first: a cut after it costs one more sign-in,
    /// a credential without a proven owner would be worse.
    fn signed_in(&self, shared: &Shared, row: &Row, raw: &str) -> Result<()> {
        let Offer {
            identity,
            contract,
            method,
            bundle,
            ..
        } = offer(raw, &shared.contract.method)?;
        ensure!(
            row.binding == self.binding && Some(method.as_str()) == native(&self.binding.provider),
            "changed binding"
        );
        self.belongs(&contract)?;
        let hash = proven(&self.binding.provider, identity.as_ref())?;
        ensure!(shared.sign_ins.agrees(&shared.scope, &hash)?, OtherIdentity);
        shared.sign_ins.finish(row, &hash)?;
        shared
            .vault()?
            .commit(&shared.contract, &bundle, None, row.generation - 1)?;
        Ok(())
    }

    fn belongs(&self, c: &Claimed) -> Result<()> {
        let b = &self.binding;
        ensure!(
            c.provider == b.provider
                && c.account == b.account_id
                && c.version == b.provider_version
                && c.digest == b.generation_digest
                && c.fingerprint == b.fingerprint,
            "another account or provider"
        );
        Ok(())
    }

    /// What the program of a Machine made of `expected`. The vault decides
    /// alone and at once, so two Machines never both win.
    fn refreshed(&self, shared: &Shared, raw: &str) -> Result<()> {
        ensure!(self.binding.method != "api-key", "keys require a person");
        let Offer {
            identity,
            contract,
            method,
            bundle,
            expected,
        } = offer(raw, &shared.contract.method)?;
        self.belongs(&contract)?;
        let vault = shared.vault()?;
        let hash = proven(&self.binding.provider, identity.as_ref())?;
        ensure!(
            method == shared.contract.method && shared.sign_ins.identity()?.as_ref() == Some(&hash),
            OtherIdentity
        );
        let machine = &self.binding.machine;
        let provider = &self.binding.provider;
        match vault.refresh(
            &shared.contract,
            &bundle,
            expected.context("no generation")?,
        )? {
            Refresh::Unchanged(_) => {}
            Refresh::Updated(status) => {
                eprintln!("Credential {} refreshed by {machine}", status.generation);
                shared.deliver_again(machine);
            }
            Refresh::Stale { current, lost } => {
                if lost && vault.refresh_refused(provider, machine, expected.unwrap_or_default())? {
                    eprintln!(
                        "Refresh of {machine} refused: credential {current} was first ({} in all)",
                        vault.refused(provider, machine).refreshes
                    );
                }
                // It works with an older one, whatever it confirmed before.
                if let Some(known) = vault.delivery(provider, machine) {
                    vault.undelivered(provider, machine, &known)?;
                }
                shared.deliver_again(machine);
            }
        }
        Ok(())
    }

    /// Send the current credential if this Machine does not have it.
    pub(in crate::host) fn deliver(&self, send: &SendFrame) -> Result<()> {
        let Some(place) = &self.place else {
            return Ok(());
        };
        let shared = &place.shared;
        let vault = shared.vault()?;
        let mut live = self.live.lock().unwrap();
        let provider = &self.binding.provider;
        let machine = &self.binding.machine;
        let (Some(recipient), Some(status)) = (live.recipient, vault.status(provider)) else {
            return Ok(());
        };
        let waits = |at: &Instant| at.elapsed() < ANSWER;
        if !live.installed || matches!(&live.delivering.cleanup, Some((_, at)) if waits(at)) {
            return Ok(());
        }
        live.delivering.cleanup = None;
        if let Some((_, generation, at)) = &live.delivering.apply {
            if waits(at) {
                return Ok(());
            }
            shared.failed(machine, *generation);
            live.delivering.apply = None;
        }
        let enrolment = sealed_for(&recipient);
        let missing = !vault
            .missing(provider, &[(machine.clone(), enrolment.clone())])
            .is_empty();
        let signed_out = status.state == State::SignedOut;
        if !(missing || !signed_out && !place.has(status.sign_in, &enrolment)?)
            || !shared
                .backoff
                .lock()
                .unwrap()
                .due(machine, status.generation, Instant::now())
        {
            return Ok(());
        }
        let envelope = vault.seal(provider, recipient, true, &shared.signer)?;
        let (request_id, generation) = (nonce()?, envelope.auth_generation);
        // A line that is just busy is asked again with the next look.
        if send(Out::ApplyProviderAuth {
            request_id: request_id.clone(),
            envelope: Box::new(envelope),
        }) {
            live.delivering.apply = Some((request_id, generation, Instant::now()));
        }
        Ok(())
    }

    fn delivered(
        &self,
        place: &Place,
        route: &Route,
        live: &mut Live,
        event: &Event,
    ) -> Result<()> {
        let Event::ProviderAuthReceipt {
            request_id,
            provider_id,
            account_id,
            auth_generation,
            replica_state,
            materialization_state,
            ..
        } = event
        else {
            return Ok(());
        };
        let shared = &place.shared;
        let vault = shared.vault()?;
        let (provider, machine) = (&self.binding.provider, &self.binding.machine);
        let Some((_, generation, _)) = live.delivering.apply.take_if(|(id, generation, _)| {
            id == request_id
                && generation == auth_generation
                && provider_id == provider
                && account_id == &self.binding.account_id
        }) else {
            return Ok(());
        };
        let wiped = vault
            .status(provider)
            .is_some_and(|s| s.state == State::SignedOut && s.generation == generation);
        let applied = if wiped {
            *replica_state != ProviderReplicaState::Failed
                && *materialization_state != Files::Failed
        } else {
            *replica_state == ProviderReplicaState::Current
                && *materialization_state == Files::Current
        };
        if !applied {
            shared.failed(machine, generation);
            return Ok(());
        }
        let enrolment = sealed_for(&live.recipient.context("no recipient")?);
        let entered = if wiped {
            match route.authority.logged_out(&route.scope, machine) {
                Ok(_) => Ok(()),
                Err(_) => Err(anyhow::anyhow!("account unavailable")),
            }
        } else {
            self.enter(place, route, generation, &enrolment)
        };
        if entered.is_err() {
            shared.failed(machine, generation);
            return entered;
        }
        // Last: whatever was cut before this only costs another delivery.
        vault.delivered(provider, (machine, &enrolment), generation)?;
        shared.backoff.lock().unwrap().forget(machine);
        Ok(())
    }

    /// This Machine holds a credential of the current sign-in. The first one
    /// opens the place. The login of the authority changes only if it is lost:
    /// what runs with it goes on, a native sign-in of before included.
    fn enter(&self, place: &Place, route: &Route, generation: u64, enrolment: &str) -> Result<()> {
        let shared = &place.shared;
        let status = shared
            .vault()?
            .status(&self.binding.provider)
            .context("not signed in")?;
        if place.has(status.sign_in, enrolment)? {
            return Ok(());
        }
        ensure!(generation >= status.sign_in, "an earlier sign-in");
        let machine = &self.binding.machine;
        let state = authority_state(route)?;
        let good = !state.all_anew
            && state.logins.get(machine).is_some_and(|l| l.usable)
            && !state.holds.iter().any(|h| {
                h.lift == ac::Lift::Login && h.login.as_ref().is_none_or(|l| l.machine == *machine)
            });
        if !good {
            ensure!(
                matches!(
                    route.authority.logged_in(
                        &route.scope,
                        ac::Login {
                            machine: machine.clone(),
                            generation,
                        }
                    ),
                    Ok(ac::Answer::Done | ac::Answer::Same)
                ),
                "sign-in refused"
            );
        }
        route
            .authority
            .admission(
                &route.scope,
                Some(route.account.as_ref().context("no account")?.admitted),
            )
            .map_err(|_| anyhow::anyhow!("admission unavailable"))?;
        let identity = shared.sign_ins.identity()?.context("no sign-in")?;
        place.first.place(
            &self.binding,
            &route.scope,
            enrolment,
            generation,
            &identity,
        )?;
        self.generation.store(generation, Ordering::Release);
        route.wake();
        Ok(())
    }

    /// The Machine is there again: nothing it missed waits any longer.
    pub(super) fn one_reconnected(&self, place: &Place) {
        place.shared.deliver_again(&self.binding.machine);
    }

    /// The provider refused the credential of one session. Counted only.
    pub(in crate::host) fn session_refused(&self) {
        if let Some(vault) = self.shared().and_then(|s| s.vault.as_ref()) {
            let _ = vault.session_refused(&self.binding.provider, &self.binding.machine);
        }
    }
}

impl Place {
    /// Whether this Machine, as it is enrolled now, confirmed this sign-in.
    fn has(&self, sign_in: u64, enrolment: &str) -> Result<bool> {
        Ok(self
            .first
            .read(None)?
            .is_some_and(|row| row.generation >= sign_in && row.who == enrolment))
    }
}

fn authority_state(route: &Route) -> Result<ac::State> {
    route
        .authority
        .state(&route.scope)
        .map_err(|_| anyhow::anyhow!("account unavailable"))
}

#[derive(Debug)]
struct OtherIdentity;
impl std::fmt::Display for OtherIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("another identity")
    }
}
impl std::error::Error for OtherIdentity {}

fn proven(provider: &str, identity: Option<&NativeIdentity>) -> Result<String> {
    let identity = identity.context("native_identity_evidence_required")?;
    ensure!(
        matches!(
            (provider, identity.authority.as_str()),
            ("codex", PORTABLE) | ("grok", "x-ai")
        ) && !identity.subject.trim().is_empty()
            && identity
                .tenant
                .as_ref()
                .is_none_or(|t| !t.trim().is_empty()),
        "invalid subscription identity"
    );
    hash(identity)
}

struct Claimed {
    provider: String,
    account: machine_wire::ProviderAccountId,
    version: String,
    digest: String,
    fingerprint: String,
}
struct Offer {
    identity: Option<NativeIdentity>,
    contract: Claimed,
    method: String,
    bundle: Bundle,
    expected: Option<u64>,
}

/// The frame as this function's own, so that its credential is wiped with it.
/// No error repeats a part of it.
fn offer(raw: &str, portable: &str) -> Result<Offer> {
    let Ok(MachineFrame::Event { event }) = machine_wire::decode(raw) else {
        anyhow::bail!("invalid candidate")
    };
    let (identity, contract, portable_schema, method, values, expected) = match event {
        Event::ServiceAuthCandidate {
            native_identity,
            provider_id,
            account_id,
            auth_method,
            provider_version,
            generation_digest,
            auth_contract_fingerprint,
            portable_schema,
            bundle,
            ..
        } => (
            native_identity,
            Claimed {
                provider: provider_id,
                account: account_id,
                version: provider_version,
                digest: generation_digest,
                fingerprint: auth_contract_fingerprint,
            },
            portable_schema,
            auth_method,
            bundle,
            None,
        ),
        Event::ProviderAuthRefreshCandidate {
            native_identity,
            provider_id,
            account_id,
            expected_generation,
            provider_version,
            generation_digest,
            auth_contract_fingerprint,
            portable_schema,
            auth_method,
            bundle,
            ..
        } => (
            native_identity,
            Claimed {
                provider: provider_id,
                account: account_id,
                version: provider_version,
                digest: generation_digest,
                fingerprint: auth_contract_fingerprint,
            },
            portable_schema,
            auth_method,
            bundle,
            Some(expected_generation),
        ),
        _ => anyhow::bail!("invalid candidate"),
    };
    Ok(Offer {
        identity,
        contract,
        method,
        bundle: Bundle {
            portable_schema,
            // Only the portable method enters the credential of a Machine.
            method_id: portable.into(),
            values,
        },
        expected,
    })
}
