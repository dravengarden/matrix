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
use clock::Instant;
use machine_wire::{NativeIdentity, ProviderMaterializationState as Files, ProviderReplicaState};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::AtomicBool,
    time::Duration,
};

/// Device identity and the portable credential are separate package methods.
fn native(provider: &str) -> Option<&'static str> {
    match provider {
        "codex" => Some(NATIVE),
        "antigravity" => Some("google-subscription"),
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

const TICK: Duration = Duration::from_millis(TICK_MS);
const TICK_MS: u64 = 10_000;
const SOON: Duration = Duration::from_millis(100);
/// An answer that did not come in this time does not come any more.
const ANSWER: Duration = Duration::from_secs(60);
const DELAYS: [u64; 6] = [5, 15, 60, 300, 900, 3600];

/// Machines whose last delivery failed: the first number of the credential, how
/// often, and when to try again. A newer credential or a new connection is tried
/// at once.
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
    /// Failed with this credential, and not on a new connection since.
    fn before(&self, machine: &str, made: u64) -> bool {
        self.0.get(machine).is_some_and(|(n, ..)| *n == made)
    }
    /// The next try at once. It still counts as one more.
    fn hurry(&mut self, machine: &str) {
        if let Some((_, _, next)) = self.0.get_mut(machine) {
            *next = Instant::now();
        }
    }
    fn forget(&mut self, machine: &str) {
        self.0.remove(machine);
    }
}

/// What the places of one account have in common.
pub(in crate::host) struct Shared {
    /// The scope of the place where a person signs in.
    pub scope: String,
    pub account: machine_wire::ProviderAccountId,
    binding: Binding,
    vault: Option<Arc<Vaulted>>,
    contract: Contract,
    signer: portable::SigningKey,
    // After a place's live lock. Never acquire a second place under it.
    // Preserve the single writer through reservation, vault commit and logout.
    sign_in_gate: Mutex<()>,
    // Highest native attempt at startup, including failed attempts on a
    // different Machine. Later shared attempts are in sign_ins and sent.
    native_floor: AtomicU64,
    sign_ins: Records,
    /// The highest number that ever left for a Machine. The vault is in no
    /// backup; after its loss the next sign-in is above this one.
    sent: Records,
    /// Every Machine with a place for this account, ready or not.
    places: BTreeSet<String>,
    /// Every Codex package this service knows. A Machine can run another one
    /// than the service names while both are updated.
    packages: BTreeSet<String>,
    backoff: Mutex<Backoff>,
    changed: tokio::sync::Notify,
    /// A delivery waits for a prompt only.
    soon: AtomicBool,
    /// The wipe on its way to a Machine without a place, with its enrolment.
    gone: Mutex<BTreeMap<String, (String, u64, Instant, String)>>,
}

/// This place of the account.
pub(super) struct Place {
    shared: Arc<Shared>,
    /// The first credential of each sign-in that its Machine confirmed.
    first: Records,
    /// That credential was confirmed with another package.
    older: AtomicBool,
    db: Journal,
    order: Mutex<Order>,
}

/// A Machine ends its idle workers when it takes a credential. A prompt that
/// meets such a worker comes back unsent. So only one of both is on its way.
#[derive(Default)]
struct Order {
    /// Until then the Machine may be taking a credential.
    taking: u64,
    /// When each prompt was let through, by attempt.
    prompts: BTreeMap<String, u64>,
    /// A prompt waits for the end of it.
    waits: bool,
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
    pub(in crate::host) fn wiping(&self) -> bool {
        self.gone.try_lock().map_or(true, |gone| {
            gone.values().any(|(_, _, at, _)| at.elapsed() < ANSWER)
        })
    }

    pub(in crate::host) fn matches_account(
        &self,
        provider: &str,
        account: &machine_wire::ProviderAccountId,
    ) -> bool {
        self.binding.provider == provider && self.account == *account
    }
    /// `login` is the place where a person signs in. Without its vault the
    /// account keeps what its Machines already have, and takes no sign-in.
    pub fn open(
        login: &Login,
        a: &Account,
        db: Journal,
        scope: &str,
        vault: Option<&account_vault::Vault>,
        places: BTreeSet<String>,
        packages: BTreeSet<String>,
    ) -> Result<Self> {
        let b = &login.binding;
        ensure!(
            matches!(
                (b.provider.as_str(), b.method.as_str()),
                ("codex", NATIVE)
                    | ("antigravity", "google-subscription")
                    | ("grok", "xai-account")
                    | ("matrix-pi-openai", "api-key")
                    | ("deepseek-harness", "api-key")
                    | ("matrix-pi-deepseek", "api-key")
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
        if login.google() {
            ensure!(
                portable_schema == "antigravity-auth-v1"
                    && projection_schema == "antigravity-home-v1"
                    && !b.account_id.is_default(),
                "wrong Google contract"
            );
        }
        let account = vault.and_then(|v| v.account(&b.account_id).ok());
        if account.is_none() {
            eprintln!("Account vault unavailable, no sign-in or refresh is kept");
        }
        let sign_ins = Records::install(db.clone(), &format!("one:{scope}"), &b.machine)?;
        // Places change only at restart. No line from the previous process
        // can complete this request. Keep its receipt even if the place returns.
        if b.provider == "codex"
            && let Some(row) = sign_ins.read(None)?
            && row.open()
            && row.binding.same_provider_account(b)
            && !places.contains(&row.binding.machine)
        {
            sign_ins.mark(&row, "cancelled")?;
        }
        // The page that asked for a key was answered by the previous process.
        if b.method == "api-key" {
            sign_ins.end_entry()?;
        }
        Ok(Self {
            scope: scope.into(),
            account: b.account_id.clone(),
            binding: b.clone(),
            vault: account,
            contract: Contract {
                provider: b.provider.clone(),
                fingerprint,
                portable_schema,
                projection_schema,
                method: if b.provider == "codex" {
                    PORTABLE.into()
                } else if login.google() {
                    "google-account".into()
                } else {
                    b.method.clone()
                },
                values: BTreeSet::from([if b.method == "api-key" {
                    "api_key"
                } else if login.google() {
                    "oauth_token"
                } else {
                    VALUE
                }
                .into()]),
            },
            signer: portable::SigningKey::open(a.service_signer.clone().context("no signer")?)?,
            sign_in_gate: Mutex::new(()),
            native_floor: AtomicU64::new(0),
            sign_ins,
            sent: Records::install(db, &format!("vault:{scope}"), &b.machine)?,
            places,
            packages,
            backoff: Mutex::default(),
            changed: tokio::sync::Notify::new(),
            soon: AtomicBool::new(false),
            gone: Mutex::default(),
        })
    }
    fn vault(&self) -> Result<&Vaulted> {
        self.vault.as_deref().context("account vault unavailable")
    }
    /// Something is to be delivered, or the time for another try has come.
    pub async fn due(&self) {
        let soon = self.soon.swap(false, Ordering::AcqRel);
        tokio::select! {
            () = self.changed.notified() => {}
            () = clock::sleep(if soon { SOON } else { TICK }) => {}
        }
    }
    fn failed(&self, machine: &str, generation: u64) {
        let made = self.status().map_or(generation, |s| s.made);
        self.backoff
            .lock()
            .unwrap()
            .failed(machine, made, Instant::now());
        eprintln!("Credential {generation} not confirmed by {machine}, tried again later");
    }
    fn status(&self) -> Option<account_vault::Status> {
        self.vault.as_ref()?.status(&self.contract.provider)
    }
    pub fn signed_out(&self) -> bool {
        self.status().is_some_and(|s| s.state == State::SignedOut)
    }
    fn over(&self, row: &Row) -> bool {
        !row.open()
            && self
                .status()
                .is_some_and(|s| s.state == State::SignedOut && row.generation <= s.generation)
    }
    /// The Machines whose copy is to go and may still be there: after a
    /// sign-out each one, and at any time one without a place. `None`: signed
    /// in, and no Machine has more than it should.
    pub fn waiting(&self) -> Option<Vec<String>> {
        let vault = self.vault.as_ref()?;
        let waiting = vault.unwiped(&self.contract.provider, &self.places);
        (self.signed_out() || !waiting.is_empty()).then_some(waiting)
    }
    /// Whether the sign-in was made for the contract of this package. If not,
    /// the account needs a new one, as in the first Matrix.
    pub fn fits(&self) -> bool {
        self.vault.as_ref().is_none_or(|v| v.fits(&self.contract))
    }
    /// The first credential whose sessions can still find what they need on
    /// `machine`: nothing was wiped there since.
    pub(super) fn begins(&self, machine: &str) -> Option<u64> {
        let vault = self.vault.as_ref()?;
        let since = vault.status(&self.contract.provider)?.since;
        Some(since.max(vault.wipe_of(&self.contract.provider, machine) + 1))
    }
    pub fn can_sign_out(&self) -> Result<bool> {
        Ok(self.status().is_some_and(|s| s.state != State::SignedOut)
            && (self.by_key() || !self.sign_ins.read(None)?.is_some_and(|r| r.open())))
    }
    /// A person enters a key here, so an open entry holds nothing yet: no
    /// provider and no Machine knows of it. It can end at any time.
    fn by_key(&self) -> bool {
        self.binding.method == "api-key"
    }
    /// Send the wipe to a Machine that has no place for this account any more.
    pub fn wipe(
        &self,
        machine: &str,
        plugins: &[machine_wire::PluginInventory],
        recipient: Option<&str>,
        send: &SendFrame,
    ) -> Result<()> {
        if !self
            .waiting()
            .is_some_and(|w| w.iter().any(|m| m == machine))
        {
            return Ok(());
        }
        let vault = self.vault()?;
        let recipient: [u8; 32] = recipient
            .and_then(|key| STANDARD.decode(key).ok()?.try_into().ok())
            .context("no recipient")?;
        let mut gone = self.gone.lock().unwrap();
        if let Some((_, generation, at, _)) = gone.get(machine) {
            if at.elapsed() < ANSWER {
                return Ok(());
            }
            self.failed(machine, *generation);
            gone.remove(machine);
        }
        let provider = &self.contract.provider;
        let current = vault.status(provider).context("not signed in")?.made;
        let due = |b: &Backoff| b.due(machine, current, Instant::now());
        if !due(&self.backoff.lock().unwrap()) {
            return Ok(());
        }
        // Nobody updates a Machine for an account that it has no place for.
        let installed = plugins.iter().any(|p| {
            p.state == machine_wire::PluginInstallationState::Active
                && p.plugin_id == *provider
                && p.generation_digest == self.binding.generation_digest
        });
        let contract = (&self.contract, installed);
        let envelope = vault.seal_wipe(contract, machine, recipient, &self.signer)?;
        let (id, generation) = (nonce()?, envelope.auth_generation);
        self.sent.above(&self.binding, generation)?;
        self.sent
            .removed_floor(&self.binding, machine, generation, &self.sign_ins)?;
        if send(Out::ApplyProviderAuth {
            request_id: id.clone(),
            envelope: Box::new(envelope),
        }) {
            let sent = (id, generation, Instant::now(), sealed_for(&recipient));
            gone.insert(machine.into(), sent);
        }
        Ok(())
    }
    /// The answer of such a Machine.
    pub fn wiped(&self, machine: &str, event: &Event) -> Result<()> {
        let id = match event {
            Event::ProviderAuthReceipt {
                request_id,
                provider_id,
                account_id,
                ..
            } if self.matches_account(provider_id, account_id) => request_id,
            Event::CommandResult {
                request_id,
                accepted: false,
                ..
            } => request_id,
            _ => return Ok(()),
        };
        let mut gone = self.gone.lock().unwrap();
        if gone.get(machine).is_none_or(|(sent, ..)| sent != id) {
            return Ok(());
        }
        let Some((_, generation, _, enrolment)) = gone.remove(machine) else {
            return Ok(());
        };
        if !wipe_applied(event, generation) {
            self.failed(machine, generation);
            return Ok(());
        }
        let provider = &self.contract.provider;
        eprintln!("The credential is gone from {machine}, which has no place");
        self.vault()?
            .wiped(provider, (machine, &enrolment), generation)
    }
    /// A new line: what was on its way there is not coming any more.
    pub fn reconnected(&self, machine: &str) {
        self.gone.lock().unwrap().remove(machine);
        self.deliver_again(machine);
    }
    #[cfg(test)]
    pub(super) fn hurry(&self, machine: &str) {
        self.backoff.lock().unwrap().hurry(machine);
    }
    pub(super) fn deliver_again(&self, machine: &str) {
        self.backoff.lock().unwrap().forget(machine);
        self.changed.notify_one();
    }
}

/// This receipt says that nothing of the credential is left there.
fn wipe_applied(event: &Event, generation: u64) -> bool {
    matches!(event, Event::ProviderAuthReceipt {
        auth_generation, replica_state, materialization_state, ..
    } if *auth_generation == generation
        && *replica_state != ProviderReplicaState::Failed
        && *materialization_state != Files::Failed)
}

impl Login {
    // Incoming refreshes hold live until the vault commit. A candidate
    // still on the Machine is observed again on the next connection.
    pub(in crate::host) fn exchanging(&self) -> bool {
        let Some(place) = &self.place else {
            return false;
        };
        let Ok(live) = self.live.try_lock() else {
            return true;
        };
        matches!(&live.delivering.apply, Some((_, _, at)) if at.elapsed() < ANSWER)
            || matches!(&live.delivering.cleanup, Some((_, at)) if at.elapsed() < ANSWER)
            || place
                .order
                .try_lock()
                .map_or(true, |order| order.taking > now())
    }

    pub(in crate::host) fn join(
        &mut self,
        shared: Arc<Shared>,
        db: Journal,
        scope: &str,
    ) -> Result<()> {
        if self.binding.provider == "codex"
            && let Some(row) = self.records.read(None)?
        {
            shared
                .native_floor
                .fetch_max(row.generation, Ordering::Relaxed);
        }
        let first = Records::install(db.clone(), &format!("at:{scope}"), &self.binding.machine)?;
        let mut older = false;
        if let Some(row) = first
            .read(None)?
            .filter(|row| row.binding.same_shared_account(&self.binding))
        {
            self.generation.store(row.generation, Ordering::Release);
            older = row.binding.fingerprint != self.binding.fingerprint;
        }
        self.place = Some(Place {
            shared,
            first,
            older: AtomicBool::new(older),
            db,
            order: Mutex::default(),
        });
        Ok(())
    }
    /// Asked for each prompt before it is claimed.
    pub(in crate::host) fn may_prompt(&self, attempt: &str) -> bool {
        let Some(place) = &self.place else {
            return true;
        };
        let mut order = place.order.lock().unwrap();
        let now = now();
        order.prompts.retain(|_, at| now < *at + TICK_MS);
        if now < order.taking {
            order.waits = true;
            place.shared.changed.notify_one();
            return false;
        }
        order.prompts.entry(attempt.into()).or_insert(now);
        true
    }
    /// No prompt is between its claim and its turn. None is sent from now on.
    /// One that does not begin within a tick holds nothing back.
    fn take(place: &Place) -> Result<bool> {
        let mut order = place.order.lock().unwrap();
        let now = now();
        for (id, at) in &order.prompts {
            let open = match place.db.attempt(id)? {
                Some((.., None | Some(actor_contract::Outcome::Unknown(_)))) => TICK_MS,
                Some(_) => 0,
                // Its claim is being written, or was refused.
                None => 1_000,
            };
            if now < at + open {
                return Ok(false);
            }
        }
        order.taking = now + TICK_MS;
        Ok(true)
    }
    /// A prompt waited, and nothing holds it any more. Asked again soon while
    /// something does.
    pub(in crate::host) fn released(&self) -> bool {
        self.place.as_ref().is_some_and(|place| {
            let mut order = place.order.lock().unwrap();
            if now() < order.taking {
                let soon = &place.shared.soon;
                soon.fetch_or(order.waits, Ordering::AcqRel);
                return false;
            }
            std::mem::take(&mut order.waits)
        })
    }
    /// Its workers can say a moment after the receipt that they end.
    fn applied(place: &Place) {
        place.order.lock().unwrap().taking = now() + 1_000;
    }
    pub(super) fn taken(&self) {
        if let Some(place) = &self.place {
            place.order.lock().unwrap().taking = 0;
        }
    }
    pub(in crate::host) fn shared(&self) -> Option<&Arc<Shared>> {
        self.place.as_ref().map(|p| &p.shared)
    }
    pub(super) fn wiped_up_to(&self) -> u64 {
        self.shared().and_then(|s| s.vault.as_ref()).map_or(0, |v| {
            v.wipe_of(&self.binding.provider, &self.binding.machine)
        })
    }
    /// The sign-in confirmed here was made for the contract of another package,
    /// and there is a new one since. Nothing that used it can go on.
    pub(super) fn over(&self) -> bool {
        self.place.as_ref().is_some_and(|place| {
            place.older.load(Ordering::Acquire)
                && place
                    .shared
                    .status()
                    .is_some_and(|s| s.since > self.generation.load(Ordering::Acquire))
        })
    }
    /// The first sign-in here whose sessions go on, if the authority holds
    /// `login` now. A login that was lost and came back moved on without a
    /// wipe; the sessions of before still find everything on their Machine.
    pub(in crate::host) fn first(&self, login: u64) -> Option<u64> {
        let place = self.place.as_ref()?;
        let machine = &self.binding.machine;
        let Some(since) = place.shared.begins(machine) else {
            return Some(login);
        };
        Some(login.min(since).max(self.wiped_up_to() + 1))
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

    pub(in crate::host) fn codex_place(&self) -> bool {
        self.binding.provider == "codex"
            && self.place.is_some()
            && self.binding.method == NATIVE
            && self.package.allows("service_login")
    }

    pub(in crate::host) fn can_run_device_login(&self) -> bool {
        let live = self.live.lock().unwrap();
        live.installed
            && live.recipient.is_some()
            && self.shared().is_some_and(|s| s.vault.is_some())
    }

    pub(in crate::host) fn sign_in_machine(&self, command: &Command) -> Result<Option<String>> {
        let id = match command {
            Command::LoginStatus(q) => q.request_id.as_deref(),
            Command::CancelLogin(q) => Some(q.request_id.as_str()),
            _ => return Ok(None),
        };
        let shared = self.shared().context("no shared account")?;
        Ok(shared.sign_ins.read(id)?.map(|row| row.binding.machine))
    }

    pub(in crate::host) fn confirmed(&self, sign_in: u64) -> bool {
        let Some(shared) = self.shared() else {
            return false;
        };
        let Some(status) = shared.status() else {
            return false;
        };
        // A refresh between reservation and completion may have consumed
        // the reserved number. Never credit an older or uncommitted login.
        sign_in <= status.sign_in
            && matches!(shared.sign_ins.latest_completed(), Ok(Some(row)) if row.generation == sign_in)
            && self.delivered_replica() == Some(status.generation)
    }

    pub(super) fn one_status(&self, place: &Place) -> Result<(bool, bool, bool)> {
        Ok((
            self.live.lock().unwrap().installed,
            place
                .shared
                .sign_ins
                .read(None)?
                .is_some_and(|r| r.open() && !(place.shared.by_key() && r.expired(now()))),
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
            (who == "local"
                && self.binding.method == "api-key"
                && !matches!(cmd, Command::Logout(_)))
                || who
                    .strip_prefix("person:")
                    .is_some_and(|s| !s.trim().is_empty()),
            "person required"
        );
        ensure!(
            route.scope == place.shared.scope
                || (self.codex_place()
                    && matches!(
                        cmd,
                        Command::BeginLogin(_) | Command::LoginStatus(_) | Command::CancelLogin(_)
                    )),
            "sign in at the account"
        );
        let records = &place.shared.sign_ins;
        let mut live = self.live.lock().unwrap();
        let _gate = place.shared.sign_in_gate.lock().unwrap();
        let by_key = place.shared.by_key();
        if by_key
            && records
                .read(None)?
                .is_some_and(|r| r.open() && r.expired(now()))
        {
            records.end_entry()?;
        }
        if let Command::Logout(q) = cmd {
            self.one_sign_out(place, route, q.generation)?;
            return Ok(None);
        }
        let id = match cmd {
            Command::BeginLogin(q) => {
                if records.read(Some(&q.operation))?.is_none() {
                    ensure!(online, "Machine offline");
                    self.one_begin(place, route, &q.operation, who, &mut live, send)?;
                }
                Some(q.operation.as_str())
            }
            Command::SubmitLoginCode(q) if self.google() || self.binding.method == "api-key" => {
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
        // A sign-out ends whatever was tried before it.
        if id.is_none() && place.shared.over(&row) {
            return Ok(None);
        }
        ensure!(
            row.who == who
                || (by_key
                    && who == "local"
                    && matches!(cmd, Command::LoginStatus(_) | Command::CancelLogin(_))),
            "different requester"
        );
        if self.codex_place()
            && route.scope == place.shared.scope
            && !place.shared.places.contains(&row.binding.machine)
            && row.binding.same_provider_account(&self.binding)
            && !row.open()
            && matches!(cmd, Command::LoginStatus(_) | Command::CancelLogin(_))
        {
            // No challenge, cancellation or other activity on this line.
            return Ok(Some(view(&row, &mut Live::default(), now())));
        }
        ensure!(
            row.binding.machine == self.binding.machine,
            "another sign-in Machine"
        );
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
            if self.google() {
                ensure!(
                    q.code.len() <= 4096 && !key.is_empty() && !key.contains(['\r', '\n', '\0']),
                    "invalid code"
                );
                ensure!(
                    live.device.as_ref() == Some(&row.id) && google_ready(route),
                    "Google sign-in unavailable"
                );
                live.challenge = None;
                ensure!(
                    send(Out::SubmitLoginCode {
                        request_id: row.id.clone(),
                        code: key.into()
                    }),
                    "code delivery unconfirmed"
                );
                live.google_submitted = Some(row.id.clone());
                return Ok(Some(view(&row, &mut live, now())));
            }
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
                && !by_key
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

    /// The credential leaves the vault at once. Its wipe goes to every Machine
    /// that may have a copy, until each confirmed it. Work that runs meets the
    /// end of its sign-in there, exactly as with a lost one.
    fn one_sign_out(&self, place: &Place, route: &Route, seen: u64) -> Result<()> {
        let shared = &place.shared;
        if shared.signed_out() {
            return Ok(());
        }
        ensure!(
            shared.can_sign_out()?,
            "not signed in, or a sign-in is open"
        );
        ensure!(self.current().unwrap_or(0) == seen, "another sign-in");
        if shared.by_key() {
            shared.sign_ins.end_entry()?;
        }
        shared.vault()?.sign_out(&self.binding.provider)?;
        eprintln!("Account signed out, its Machines are to confirm");
        shared.changed.notify_one();
        // What is not marked here is marked when its Machine confirms.
        for machine in authority_state(route)?.logins.keys() {
            let _ = route.authority.logged_out(&route.scope, machine);
        }
        Ok(())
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
                && (!self.google() || google_ready(route))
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
            .chain(vault.status(&self.binding.provider).map(|s| s.used))
            .chain(shared.sent.read(None)?.map(|r| r.generation))
            .fold(
                state.lost.max(shared.native_floor.load(Ordering::Relaxed)),
                u64::max,
            );
        // The one before may have lost its page. It can save nothing any more.
        if shared.by_key() {
            shared.sign_ins.end_entry()?;
        }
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
            if self.google() {
                live.awaiting_browser = Some(row.id.clone());
            }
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
            Event::ProviderAuthRefreshCandidate { .. } => {
                if self.google() {
                    let recipient = live.recipient.context("no recipient")?;
                    let status = shared.status().context("not signed in")?;
                    ensure!(
                        live.installed
                            && google_ready(route)
                            && self.current().is_some()
                            && place.has(&self.binding, status.sign_in, &sealed_for(&recipient))?,
                        "Google refresh unavailable"
                    );
                }
                return self.refreshed(shared, raw).inspect_err(|error| {
                    eprintln!("Refresh of {} not taken: {error}", self.binding.machine);
                });
            }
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
                    self.taken();
                    route.wake();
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
        if route.scope != shared.scope && !self.codex_place() {
            return Ok(());
        }
        let _gate = shared.sign_in_gate.lock().unwrap();
        let Some(row) = shared
            .sign_ins
            .read(None)?
            .filter(|r| r.open() && r.binding == self.binding)
        else {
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
                input_required: true,
                secret_input: false,
                expires_at_ms,
                ..
            } if active
                && provider == "antigravity"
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
                let kept = if self.google()
                    && (live.google_submitted.take().as_ref() != Some(&row.id)
                        || !live.installed
                        || !google_ready(route))
                {
                    Err(anyhow::anyhow!("Google sign-in unavailable"))
                } else {
                    self.signed_in(shared, &row, raw)
                };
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
                        let reason =
                            if error.is::<OtherIdentity>() && self.binding.provider == "grok" {
                                "Another xAI account. Sign in with the one used before."
                            } else if error.is::<OtherIdentity>() && self.google() {
                                "The Google account does not match this sign-in."
                            } else if error.is::<OtherIdentity>() {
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
        ensure!(
            contract.version == self.binding.provider_version
                && contract.digest == self.binding.generation_digest,
            "another package"
        );
        let hash = proven(&self.binding, identity.as_ref())?;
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
            c.provider == b.provider && c.account == b.account_id && c.fingerprint == b.fingerprint,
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
        ensure!(
            (contract.digest == self.binding.generation_digest
                && contract.version == self.binding.provider_version)
                || (self.binding.provider == "codex" && shared.packages.contains(&contract.digest)),
            "another package"
        );
        let vault = shared.vault()?;
        let hash = proven(&self.binding, identity.as_ref())?;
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
    pub(in crate::host) fn deliver(&self, route: &Route, send: &SendFrame) -> Result<()> {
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
        // The package has another contract: every Machine would refuse it.
        if !signed_out && !shared.fits() {
            return Ok(());
        }
        if !(missing || !signed_out && !place.has(&self.binding, status.sign_in, &enrolment)?)
            || !shared
                .backoff
                .lock()
                .unwrap()
                .due(machine, status.made, Instant::now())
        {
            return Ok(());
        }
        // A program that outlived the wipe can write into its home again. Its
        // Machine then takes no credential until that is gone too. A Machine
        // with a login in use has only missed a newer one: never wipe that.
        let again = self.current().is_none()
            && vault.owes_since_wipe(provider, machine)
            && shared.backoff.lock().unwrap().before(machine, status.made);
        // Files of another contract: the Machine takes nothing beside them.
        let over = self.over() && vault.wipe_of(provider, machine) < status.since;
        let wipe = signed_out || again || over;
        // Missing proof is not a busy connection. Leave the ordinary timer in charge.
        // A revocation still has to reach the Machine, including a repeated wipe.
        if !wipe && self.google() && !google_ready(route) {
            return Ok(());
        }
        let envelope = if wipe {
            vault.seal_wipe((&shared.contract, true), machine, recipient, &shared.signer)?
        } else {
            vault.offered(provider, (machine, &enrolment))?;
            vault.seal(provider, recipient, &shared.signer)?
        };
        let (request_id, generation) = (nonce()?, envelope.auth_generation);
        shared.sent.above(&shared.binding, generation)?;
        self.records
            .native_floor(&self.binding, generation, &shared.sign_ins)?;
        if !Self::take(place)? {
            shared.soon.store(true, Ordering::Release);
            return Ok(());
        }
        // A line that is just busy is asked again soon.
        if send(Out::ApplyProviderAuth {
            request_id: request_id.clone(),
            envelope: Box::new(envelope),
        }) {
            live.delivering.apply = Some((request_id, generation, Instant::now()));
        } else {
            self.taken();
            shared.soon.store(true, Ordering::Release);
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
        Self::applied(place);
        let signed_out = shared.signed_out();
        let wiped = vault.wipe_of(provider, machine) == generation
            || vault
                .status(provider)
                .is_some_and(|s| s.state == State::SignedOut && s.generation == generation);
        let applied = if wiped {
            wipe_applied(event, generation)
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
        if wiped {
            vault.wiped(provider, (machine, &enrolment), generation)?;
            if !signed_out {
                shared.backoff.lock().unwrap().hurry(machine);
                shared.changed.notify_one();
                return Ok(());
            }
        } else {
            vault.delivered(provider, (machine, &enrolment), generation)?;
        }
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
        if place.has(&self.binding, status.sign_in, enrolment)? {
            return Ok(());
        }
        ensure!(generation >= status.sign_in, "an earlier sign-in");
        let machine = &self.binding.machine;
        let state = authority_state(route)?;
        let wipe = self.wiped_up_to();
        let good = !self.over()
            && !state.all_anew
            && state
                .logins
                .get(machine)
                .is_some_and(|l| l.usable && l.generation > wipe)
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
        place.older.store(false, Ordering::Release);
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
    fn has(&self, binding: &Binding, sign_in: u64, enrolment: &str) -> Result<bool> {
        Ok(self.first.read(None)?.is_some_and(|row| {
            row.binding.same_shared_account(binding)
                && row.generation >= sign_in
                && row.who == enrolment
                && self.shared.begins(&row.binding.machine) <= Some(row.generation)
        }))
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

fn admitted(route: &Route) -> bool {
    route.account.as_ref().is_some_and(|a| a.admitted)
        && authority_state(route)
            .is_ok_and(|s| s.owner == ac::Owner::New && s.admitted == Some(true))
}
/// Whether the shared sign-in of this account may be asked for its limits.
pub(in crate::host) fn usage_ready(route: &Route) -> bool {
    route.login().is_some_and(|login| {
        if login.google() {
            google_ready(route)
        } else {
            admitted(route)
        }
    })
}
pub(in crate::host) fn google_ready(route: &Route) -> bool {
    admitted(route)
        && route
            .service
            .floor
            .get()
            .is_some_and(|check| check(machine_link::Vendor::Google).is_ok())
}

fn proven(binding: &Binding, identity: Option<&NativeIdentity>) -> Result<String> {
    let identity = identity.context("native_identity_evidence_required")?;
    let provider = binding.provider.as_str();
    if provider == "antigravity" {
        ensure!(
            identity.authority == "google"
                && identity.subject == binding.account_id.as_str()
                && identity.tenant.is_none(),
            "invalid Google identity"
        );
        return hash(identity);
    }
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

impl Login {
    /// A Codex account whose credential is the one of the vault. Before the
    /// first shared sign-in it still is the native one of a Machine.
    pub(in crate::host) fn shared_codex(&self) -> Option<account_vault::Status> {
        (self.binding.provider == "codex")
            .then(|| self.shared()?.status())
            .flatten()
    }
    /// Quota belongs to the sign-in, independent of which replica answered.
    /// A refresh of its credential keeps it.
    pub(in crate::host) fn usage_login(&self) -> Option<u64> {
        let status = match (self.shared_codex(), self.shared()) {
            (Some(status), _) => status,
            (None, Some(shared)) if self.google() => shared.status()?,
            _ => return self.current(),
        };
        (self.shared()?.fits() && status.state == State::Ready).then_some(status.sign_in)
    }
    /// The turns of Codex are kept by the number that its sessions carry.
    pub(in crate::host) fn activity_login(&self) -> Option<u64> {
        if self.google() {
            self.usage_login()
        } else {
            self.current()
        }
    }
    /// Where a worker's own observation belongs: its account and sign-in.
    /// Nothing for one that still runs on a sign-in from before the vault.
    pub(in crate::host) fn observed_for(&self, scope: &str, pin: u64) -> Option<(String, u64)> {
        if self.shared_codex().is_none() {
            return Some((scope.to_owned(), pin));
        }
        let begins = self.shared()?.begins(&self.binding.machine)?;
        (pin >= begins)
            .then(|| Some((self.stands_for()?.to_owned(), self.usage_login()?)))
            .flatten()
    }
    pub(super) fn usage_replica(&self) -> Option<u64> {
        (self.google() || self.binding.provider == "codex")
            .then(|| self.delivered_replica())
            .flatten()
    }
    /// A limit that is used up is what a person wants to read. It does not
    /// stop a question about Codex. Every other hold does, and for Google all.
    pub(super) fn passes(&self, hold: &ac::Hold) -> bool {
        self.binding.provider == "codex"
            && matches!(
                hold.reason.as_str(),
                "usageLimitExceeded"
                    | "usage_limit"
                    | "quota"
                    | "rate_limited"
                    | "serverOverloaded"
            )
    }
    pub(in crate::host) fn confirmed_credential(
        &self,
    ) -> Option<(machine_wire::ProviderAccountId, u64)> {
        let shared = self.shared()?;
        let status = shared.status()?;
        (self.binding.provider == "codex"
            && shared.fits()
            && self.delivered_replica()? == status.generation)
            .then(|| (self.binding.account_id.clone(), status.made))
    }
    pub(super) fn delivered_replica(&self) -> Option<u64> {
        let shared = self.shared()?;
        let b = &self.binding;
        let status = shared.status()?;
        if self.current()? < status.sign_in || status.state != State::Ready {
            return None;
        }
        // Claim holds the link. Delivery takes live before the link.
        // Check installation and recipient under one nonblocking lock.
        let recipient = {
            let live = self.live.try_lock().ok()?;
            if !live.installed {
                return None;
            }
            live.recipient?
        };
        let d = shared
            .vault()
            .ok()?
            .delivery(&b.provider, &b.machine)?
            .delivery;
        (d.enrolment == sealed_for(&recipient)
            && d.generation == status.generation
            && d.wipe < status.generation)
            .then_some(status.generation)
    }
    pub(super) fn while_current<T>(&self, generation: u64, send: impl FnOnce() -> T) -> Option<T> {
        let shared = self.shared()?;
        shared
            .vault()
            .ok()?
            .with_ready(&self.binding.provider, generation, send)
            .ok()
    }
}

#[cfg(test)]
impl Shared {
    pub(super) fn assert_gate_held(&self) {
        assert!(matches!(
            self.sign_in_gate.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
    }
}
