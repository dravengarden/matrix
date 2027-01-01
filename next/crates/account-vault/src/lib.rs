//! The one credential of an account that every Machine uses.
//!
//! Ported from the named accounts of Matrix `store/provider_service`. The
//! service owns the generation and the encrypted bundle. Machines only hold
//! replicas, sealed to each of them. A refresh is a compare-and-set on the
//! exact generation the Machine used; a sign-out is a newer wipe generation.
//! This crate decides nothing about identity or admission: the caller proves
//! both before it commits.
mod bundle;
mod deliveries;
mod files;
mod idle;
pub use idle::{Phase, Renewal};
mod google;
mod refusals;
#[cfg(test)]
mod tests;

pub use bundle::{Bundle, Contract};
pub use deliveries::{Delivery, Distribution, Observed, Recipient};
pub use refusals::Refused;

use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use machine_wire::{ProviderAccountId, ProviderAuthAction, SealedProviderAuth};
use provider_plugins::{Sealing, Signer};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const SCHEMA: u16 = 1;
const DOMAIN: &str = "account-vault-v1";
/// The Machine link carries no larger credential.
const MAX_BUNDLE: usize = 1024 * 1024;
const MAX_ACCOUNTS: usize = 128;
const TAG: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ready,
    /// The provider refused this generation. It stays on every Machine and a
    /// valid refresh of exactly this generation repairs it.
    Expired,
    SignedOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub provider: String,
    pub generation: u64,
    /// The first number of this credential. Only a wipe elsewhere raised it.
    pub made: u64,
    /// The generation of the sign-in that this one was refreshed from.
    pub sign_in: u64,
    /// The first sign-in after the last sign-out. No Machine with a place lost
    /// what a session pinned to a credential since then needs.
    pub since: u64,
    /// The highest number that was ever used, for a wipe of one Machine too.
    pub used: u64,
    pub state: State,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refresh {
    /// Another writer was first. Its credential must go back to this Machine.
    /// Not `lost`: the offer is the current credential, sent once more.
    Stale {
        current: u64,
        lost: bool,
    },
    Unchanged(Status),
    Updated(Status),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    renewal: Option<Renewal>,
    schema: u16,
    provider: String,
    account: ProviderAccountId,
    generation: u64,
    /// The first number of this credential. A higher one only got it past the
    /// wipe of one Machine: whoever holds a number in between is current.
    made: u64,
    sign_in: u64,
    since: u64,
    used: u64,
    state: State,
    fingerprint: String,
    portable_schema: String,
    projection_schema: String,
    nonce: String,
    ciphertext: String,
    updated_at_ms: u64,
}

impl Stored {
    fn fits(&self, contract: &Contract) -> bool {
        self.fingerprint == contract.fingerprint
            && self.portable_schema == contract.portable_schema
            && self.projection_schema == contract.projection_schema
    }
    fn status(&self) -> Status {
        Status {
            provider: self.provider.clone(),
            generation: self.generation,
            made: self.made,
            sign_in: self.sign_in,
            since: self.since,
            used: self.used,
            state: self.state,
        }
    }

    fn validate(&self) -> Result<()> {
        ensure!(self.schema == SCHEMA, "unsupported vault schema");
        ensure!(
            0 < self.since
                && self.since <= self.sign_in
                && self.sign_in <= self.made
                && self.made <= self.generation
                && self.generation <= self.used,
            "invalid vault generation"
        );
        bundle::admit(
            &self.provider,
            &self.fingerprint,
            &self.portable_schema,
            &self.projection_schema,
        )
    }

    /// Every field that says what the credential is. A changed file cannot
    /// turn one account, generation or state into another.
    fn aad(&self) -> String {
        let signed_out = self.state == State::SignedOut;
        let mut aad = format!(
            "{DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{signed_out}\n",
            self.provider,
            self.account.as_str(),
            self.generation,
            self.made,
            self.sign_in,
            self.since,
            self.used,
            self.fingerprint,
            self.portable_schema,
            self.projection_schema,
        );
        if let Some(op) = &self.renewal {
            aad.push_str(&serde_json::to_string(op).expect("renewal"));
        }
        aad
    }
}

pub struct Vault {
    root: PathBuf,
    accounts: Mutex<BTreeMap<ProviderAccountId, Arc<Account>>>,
    unavailable: Vec<ProviderAccountId>,
    // Dropped after the accounts: they lie below this lock.
    _owner: files::Owner,
}

impl Vault {
    /// Take the vault below `data`. One damaged account is left out and named
    /// by `unavailable`; the others stay in service.
    pub fn open(data: &Path) -> Result<Self> {
        // The data location may be a host-managed link. Nothing below it may.
        let root = fs::canonicalize(data)?.join("account-vault");
        files::private_directory(&root)?;
        let owner = files::Owner::take(&root)?;
        files::private_directory(&root.join("accounts"))?;
        let mut vault = Self {
            root,
            accounts: Mutex::default(),
            unavailable: Vec::new(),
            _owner: owner,
        };
        let mut unavailable = Vec::new();
        for entry in fs::read_dir(vault.root.join("accounts"))? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if let Ok(id) = ProviderAccountId::try_from(name)
                && vault.account(&id).is_err()
            {
                unavailable.push(id);
            }
        }
        vault.unavailable = unavailable;
        Ok(vault)
    }

    pub fn unavailable(&self) -> &[ProviderAccountId] {
        &self.unavailable
    }

    /// Open or create the place of one account. Only the configured accounts
    /// may be passed; whatever a Machine reports goes through `existing`.
    pub fn account(&self, id: &ProviderAccountId) -> Result<Arc<Account>> {
        ensure!(!id.is_default(), "the vault holds named accounts only");
        let mut accounts = self.accounts.lock().unwrap();
        if let Some(account) = accounts.get(id) {
            return Ok(account.clone());
        }
        ensure!(accounts.len() < MAX_ACCOUNTS, "too many vault accounts");
        let root = self.root.join("accounts").join(id.as_str());
        let account = Arc::new(Account::open(root, id.clone())?);
        accounts.insert(id.clone(), account.clone());
        Ok(account)
    }

    /// Never creates anything.
    pub fn existing(&self, id: &ProviderAccountId) -> Option<Arc<Account>> {
        self.accounts.lock().unwrap().get(id).cloned()
    }
}

/// One credential lineage with its own key and owner lock.
pub struct Account {
    root: PathBuf,
    id: ProviderAccountId,
    key: Zeroizing<[u8; 32]>,
    providers: RwLock<BTreeMap<String, Stored>>,
    deliveries: Mutex<deliveries::Deliveries>,
    refusals: Mutex<refusals::Refusals>,
    _owner: files::Owner,
}

impl Account {
    fn open(root: PathBuf, id: ProviderAccountId) -> Result<Self> {
        files::private_directory(&root)?;
        files::private_directory(&root.join("providers"))?;
        let owner = files::Owner::take(&root)?;
        let key = files::key(&root.join("vault.key"))?;
        let mut providers = BTreeMap::new();
        for entry in fs::read_dir(root.join("providers"))? {
            let path = entry?.path();
            if path.extension().is_none_or(|kind| kind != "json") {
                continue;
            }
            let stored: Stored = serde_json::from_slice(&fs::read(&path)?)
                .map_err(|_| anyhow!("damaged vault entry"))?;
            stored.validate()?;
            ensure!(
                stored.account == id
                    && path
                        .file_stem()
                        .is_some_and(|name| name == &*stored.provider),
                "vault entry belongs elsewhere"
            );
            providers.insert(stored.provider.clone(), stored);
        }
        let deliveries = deliveries::Deliveries::load(&root);
        let refusals = refusals::Refusals::load(&root);
        let account = Self {
            root,
            id,
            key,
            providers: RwLock::new(providers),
            deliveries: Mutex::new(deliveries),
            refusals: Mutex::new(refusals),
            _owner: owner,
        };
        for stored in account.providers.read().unwrap().values() {
            let plain = account.decrypt(stored)?;
            if stored.state != State::SignedOut {
                let bundle = bundle::decode(&plain)?;
                ensure!(
                    bundle.portable_schema == stored.portable_schema,
                    "vault entry has another schema"
                );
            }
        }
        Ok(account)
    }

    pub fn status(&self, provider: &str) -> Option<Status> {
        self.providers
            .read()
            .unwrap()
            .get(provider)
            .map(Stored::status)
    }

    /// Whether what is kept for this provider was made for `contract`. A
    /// package with another one takes no credential before a new sign-in.
    pub fn fits(&self, contract: &Contract) -> bool {
        let providers = self.providers.read().unwrap();
        providers
            .get(&contract.provider)
            .is_none_or(|stored| stored.fits(contract))
    }

    /// Run `operation` while exactly this generation is current and usable.
    /// No refresh, sign-in or sign-out can come between check and effect.
    pub fn with_ready<T>(
        &self,
        provider: &str,
        generation: u64,
        operation: impl FnOnce() -> T,
    ) -> Result<T> {
        let providers = self.providers.read().unwrap();
        let stored = providers.get(provider).context("account not signed in")?;
        ensure!(
            stored.renewal.is_none() && stored.state == State::Ready,
            "account not ready"
        );
        ensure!(
            stored.generation == generation,
            "account generation changed"
        );
        Ok(operation())
    }

    /// A completed sign-in becomes the next generation, always above `floor`:
    /// the generations of the account's native sign-ins on its Machines. So a
    /// number names either a native sign-in or a vault generation, never both.
    pub fn commit(
        &self,
        contract: &Contract,
        bundle: &Bundle,
        expected: Option<u64>,
        floor: u64,
    ) -> Result<Status> {
        contract.check(bundle)?;
        let mut providers = self.providers.write().unwrap();
        if let Some(row) = providers.get(&contract.provider) {
            self.check_recovery(row, bundle)?;
        }
        let current = providers
            .get(&contract.provider)
            .map_or(0, |s| s.generation);
        ensure!(
            expected.is_none_or(|expected| expected == current),
            "account generation changed; sign in again"
        );
        self.store(&mut providers, contract, bundle, floor, None)
    }

    /// A Machine offers what its provider program made of `generation`. Only
    /// the first writer advances it. The loser never overwrites the winner.
    pub fn refresh(
        &self,
        contract: &Contract,
        bundle: &Bundle,
        generation: u64,
    ) -> Result<Refresh> {
        contract.check(bundle)?;
        let mut providers = self.providers.write().unwrap();
        let current = providers
            .get(&contract.provider)
            .context("account not signed in")?;
        ensure!(current.renewal.is_none(), "renewal pending");
        if !(current.made..=current.generation).contains(&generation) {
            return Ok(Refresh::Stale {
                current: current.generation,
                lost: current.state == State::SignedOut
                    || !bundle::decode(&self.decrypt(current)?)?.materially_equals(bundle),
            });
        }
        ensure!(
            current.state != State::SignedOut,
            "a signed-out account cannot be refreshed"
        );
        ensure!(
            current.fits(contract),
            "account contract changed; sign in again"
        );
        let held = bundle::decode(&self.decrypt(current)?)?;
        ensure!(
            held.method_id == bundle.method_id,
            "a refresh cannot change the sign-in method"
        );
        if held.materially_equals(bundle)
            || (contract.provider == "antigravity"
                && current.state == State::Ready
                && google::antigravity_refresh_redundant(&held, bundle, now() as i64))
        {
            return Ok(Refresh::Unchanged(current.status()));
        }
        let sign_in = Some(current.sign_in);
        self.store(&mut providers, contract, bundle, 0, sign_in)
            .map(Refresh::Updated)
    }

    /// Only the exact generation the provider refused expires. Nothing is
    /// wiped, and a newer sign-in is never touched by a late report.
    pub fn expire(&self, provider: &str, generation: u64) -> Result<Option<Status>> {
        let mut providers = self.providers.write().unwrap();
        let Some(stored) = providers.get(provider) else {
            return Ok(None);
        };
        ensure!(stored.renewal.is_none(), "renewal pending");
        if stored.generation != generation || stored.state == State::SignedOut {
            return Ok(None);
        }
        if stored.state == State::Expired {
            return Ok(Some(stored.status()));
        }
        let stored = Stored {
            state: State::Expired,
            updated_at_ms: now(),
            ..stored.clone()
        };
        self.replace(&mut providers, stored).map(Some)
    }

    /// Only on an explicit sign-out. The credential leaves the vault and the
    /// newer empty generation goes to every Machine, also to one that is away.
    pub fn sign_out(&self, provider: &str) -> Result<Status> {
        let mut providers = self.providers.write().unwrap();
        let current = providers.get(provider).context("account not signed in")?;
        ensure!(current.renewal.is_none(), "renewal pending");
        if current.state == State::SignedOut {
            return Ok(current.status());
        }
        let generation = next(current.used)?;
        let mut stored = Stored {
            generation,
            made: generation,
            used: generation,
            state: State::SignedOut,
            updated_at_ms: now(),
            ..current.clone()
        };
        self.encrypt(&mut stored, &[])?;
        self.replace(&mut providers, stored)
    }

    /// The current generation for a Machine with a place: the credential, or
    /// its wipe after a sign-out.
    pub fn seal(
        &self,
        provider: &str,
        recipient: [u8; 32],
        signer: &impl Signer,
    ) -> Result<SealedProviderAuth> {
        let stored = self
            .providers
            .read()
            .unwrap()
            .get(provider)
            .cloned()
            .context("account not signed in")?;
        ensure!(stored.renewal.is_none(), "renewal pending");
        let (action, plain) = if stored.state == State::SignedOut {
            (ProviderAuthAction::Wipe, Zeroizing::default())
        } else {
            (ProviderAuthAction::Apply, self.decrypt(&stored)?)
        };
        let generation = stored.generation;
        self.sealed(stored, generation, action, &plain, recipient, signer)
    }

    /// The wipe for a Machine that has no place any more, whatever the state of
    /// the account. A Machine takes only a higher number than the one it has,
    /// so it gets one that no credential ever had or gets. A Machine compares
    /// the contract even for a wipe: that of its own package, which is
    /// `contract` when it has the package that runs now, and else the one it
    /// got its copy with.
    pub fn seal_wipe(
        &self,
        (contract, installed): (&Contract, bool),
        machine: &str,
        recipient: [u8; 32],
        signer: &impl Signer,
    ) -> Result<SealedProviderAuth> {
        let provider = &*contract.provider;
        let mut providers = self.providers.write().unwrap();
        let mut stored = providers
            .get(provider)
            .cloned()
            .context("account not signed in")?;
        let number = if stored.state == State::SignedOut {
            stored.generation
        } else {
            let used = next(stored.used)?;
            self.renumber(&mut providers, &stored, stored.generation, used)?;
            self.wiping(provider, machine, used)?;
            used
        };
        let action = ProviderAuthAction::Wipe;
        let named = if installed {
            Some((
                contract.fingerprint.clone(),
                contract.projection_schema.clone(),
            ))
        } else {
            self.delivery(provider, machine)
                .and_then(|known| known.delivery.contract)
        };
        if let Some(named) = named {
            (stored.fingerprint, stored.projection_schema) = named;
        }
        self.sealed(stored, number, action, &[], recipient, signer)
    }

    /// The same credential once more, under a number above every wipe.
    pub(crate) fn renew(&self, provider: &str) -> Result<()> {
        let mut providers = self.providers.write().unwrap();
        let stored = providers
            .get(provider)
            .cloned()
            .context("account not signed in")?;
        let number = next(stored.used)?;
        self.renumber(&mut providers, &stored, number, number)
    }

    fn renumber(
        &self,
        providers: &mut BTreeMap<String, Stored>,
        stored: &Stored,
        generation: u64,
        used: u64,
    ) -> Result<()> {
        ensure!(stored.renewal.is_none(), "renewal pending");
        let plain = self.decrypt(stored)?;
        let mut stored = Stored {
            generation,
            used,
            updated_at_ms: now(),
            ..stored.clone()
        };
        self.encrypt(&mut stored, &plain)?;
        self.replace(providers, stored)?;
        Ok(())
    }

    fn sealed(
        &self,
        stored: Stored,
        auth_generation: u64,
        action: ProviderAuthAction,
        plain: &[u8],
        recipient: [u8; 32],
        signer: &impl Signer,
    ) -> Result<SealedProviderAuth> {
        provider_plugins::seal(
            Sealing {
                provider_id: stored.provider,
                account_id: self.id.clone(),
                auth_generation,
                auth_contract_fingerprint: stored.fingerprint,
                projection_schema: stored.projection_schema,
                action,
                recipient,
            },
            plain,
            signer,
        )
        .map_err(anyhow::Error::msg)
    }

    fn store(
        &self,
        providers: &mut BTreeMap<String, Stored>,
        contract: &Contract,
        bundle: &Bundle,
        floor: u64,
        sign_in: Option<u64>,
    ) -> Result<Status> {
        let plain = Zeroizing::new(serde_json::to_vec(bundle)?);
        ensure!(plain.len() <= MAX_BUNDLE, "credential too large");
        let before = providers.get(&contract.provider);
        let generation = next(before.map_or(0, |b| b.used).max(floor))?;
        if let Some(before) = before.filter(|before| !before.fits(contract)) {
            let was = (before.fingerprint.clone(), before.projection_schema.clone());
            self.outdated(&contract.provider, &was)?;
        }
        // Files made for another contract serve no session of this one.
        let goes_on = |before: &&Stored| before.state != State::SignedOut && before.fits(contract);
        let mut stored = Stored {
            renewal: None,
            schema: SCHEMA,
            provider: contract.provider.clone(),
            account: self.id.clone(),
            generation,
            made: generation,
            sign_in: sign_in.unwrap_or(generation),
            since: before
                .filter(goes_on)
                .map_or(generation, |before| before.since),
            used: generation,
            state: State::Ready,
            fingerprint: contract.fingerprint.clone(),
            portable_schema: contract.portable_schema.clone(),
            projection_schema: contract.projection_schema.clone(),
            nonce: String::new(),
            ciphertext: String::new(),
            updated_at_ms: now(),
        };
        self.encrypt(&mut stored, &plain)?;
        self.replace(providers, stored)
    }

    fn replace(&self, providers: &mut BTreeMap<String, Stored>, stored: Stored) -> Result<Status> {
        stored.validate()?;
        let path = self
            .root
            .join("providers")
            .join(format!("{}.json", stored.provider));
        files::write(&path, &serde_json::to_vec(&stored)?)?;
        let status = stored.status();
        providers.insert(stored.provider.clone(), stored);
        Ok(status)
    }

    fn encrypt(&self, stored: &mut Stored, plain: &[u8]) -> Result<()> {
        let mut nonce = [0; 24];
        getrandom::fill(&mut nonce).map_err(|_| anyhow!("randomness unavailable"))?;
        let sealed = XChaCha20Poly1305::new((&*self.key).into())
            .encrypt(
                (&nonce).into(),
                Payload {
                    msg: plain,
                    aad: stored.aad().as_bytes(),
                },
            )
            .map_err(|_| anyhow!("vault encryption failed"))?;
        stored.nonce = STANDARD.encode(nonce);
        stored.ciphertext = STANDARD.encode(sealed);
        Ok(())
    }

    fn decrypt(&self, stored: &Stored) -> Result<Zeroizing<Vec<u8>>> {
        let nonce: [u8; 24] = STANDARD
            .decode(&stored.nonce)?
            .try_into()
            .map_err(|_| anyhow!("damaged vault nonce"))?;
        let sealed = STANDARD.decode(&stored.ciphertext)?;
        ensure!(sealed.len() <= MAX_BUNDLE + TAG, "vault entry too large");
        ensure!(
            (stored.state == State::SignedOut) == (sealed.len() == TAG),
            "vault entry does not fit its state"
        );
        XChaCha20Poly1305::new((&*self.key).into())
            .decrypt(
                (&nonce).into(),
                Payload {
                    msg: &sealed,
                    aad: stored.aad().as_bytes(),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| anyhow!("vault authentication failed"))
    }
}

fn next(generation: u64) -> Result<u64> {
    generation
        .checked_add(1)
        .filter(|next| *next != u64::MAX)
        .context("account generations exhausted")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |passed| passed.as_millis() as u64)
}
