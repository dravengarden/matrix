//! Opt-in SessionHome startup. Pins use unpadded base64url, with P-256 DER
//! SPKI for WebAuthn and composite ML-DSA-65 + Ed25519 public keys for Cardea.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Weak},
};

use crate::{
    actor_ledger::{DEFAULT_WAL_CAP_FRAMES, HomeWriter},
    actor_runtime::{ActorPackExecutor, ActorRuntimeHost, ProposalExecutor, TurnAdmission},
    core::Hub,
    file_origin::{self, Origins},
};
use crate::{
    deploy_activator::{CardeaV4DeployConsumeClient, DeployConsumeClient, DeployReceiptProfile},
    oidc::OidcProvider,
    store::Store,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use cardea_core::kernel_v4::hybrid::{
    Context as HybridContext, KeyAlg, PUBLIC_KEY_LEN, PublicKey, components_disjoint, decode_exact,
};
use matrix_codeact_runtime::bluegreen_pool::{
    DrainOutcome, MultithreadProbe, PoolBackend, PoolInstance, WorkerdCommandSpec,
};
use matrix_server_auth::deploy_approval::ReceiptProfile;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    HomeAdmissionConfig, HomeAdmissionHost, HomeAdmissionHttpService, MAX_NETMAP_JWS_LEN,
    NETMAP_JWS_TYP, Netmap, NetmapFloorState, NetmapVerifyError, OwnerKeyPins, RecoveryEvidence,
    epoch_record,
};
use crate::server::{
    call_actor::{CallActor, approvals::ApprovalActor},
    catalog::CatalogActor,
    library::LibraryActor,
    notice_actor::NoticeActor,
    principal::PrincipalActor,
    session_actor::{SessionActor, service::Service},
    task_actor::TaskActor,
};
use crate::{home_admission::NodeRole, oidc::cardea_v4::Profile};

const CONFIG_SCHEMA: &str = "dravengarden.matrix.home-admission/v1";
const FLOOR_SCHEMA: &str = "dravengarden.matrix.netmap-floors/v1";
const SNAPSHOT: &str = "netmap-floors.json";

pub type Disconnect = Arc<dyn Fn(&[String]) -> Result<()> + Send + Sync>;

pub struct NoPackPoolBackend;

impl MultithreadProbe for NoPackPoolBackend {
    fn supports_multithreaded(&self) -> bool {
        false
    }
}

impl PoolBackend for NoPackPoolBackend {
    async fn spawn_candidate(
        &self,
        _: &PoolInstance,
        _: &WorkerdCommandSpec,
    ) -> Result<(), String> {
        Err("no Pack generation active".into())
    }

    async fn preflight_health(&self, _: &PoolInstance) -> Result<(), String> {
        Err("no Pack generation active".into())
    }

    async fn terminate_instance(&self, _: &PoolInstance) {}
}

pub struct OpenedHomeAdmission<B = NoPackPoolBackend, E = ProposalExecutor> {
    // Moving the service out must also transfer the writer and floor lease.
    runtime: Option<Weak<ActorRuntimeHost<B, E>>>,
    #[cfg(all(test, target_os = "linux"))]
    checkpoints: crate::actor_ledger::CheckpointController,
    #[cfg(all(test, target_os = "linux"))]
    worker: Option<tests::LiveWorker>,
    pub service: Arc<HomeAdmissionHttpService>,
}

impl<B: PoolBackend, E: ActorPackExecutor> OpenedHomeAdmission<B, E> {
    pub fn runtime(&self) -> Result<Arc<ActorRuntimeHost<B, E>>> {
        self.runtime
            .as_ref()
            .context("Pack runtime managed by deployer")?
            .upgrade()
            .context("Home runtime closed")
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn ledger_scalar(&self, sql: &str) -> i64 {
        self.checkpoints
            .with_reader(|db| Ok(db.query_row(sql, [], |row| row.get(0))?))
            .expect("query home ledger scalar")
    }

    /// Switch the storm guard on, as the first attempt to move a session does.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn guard(&self) {
        let ledger = self.service.ledger().await.expect("a Home with a ledger");
        let enforce = |home: &mut crate::actor_ledger::HomeWriter| home.enforce_guard();
        ledger
            .write(crate::actor_ledger::WriteClass::Control, enforce)
            .expect("switch the guard on");
    }

    pub async fn shutdown(&self) -> Result<()> {
        if let Some(DrainOutcome::ForcedAfterTimeout { remaining_leases }) =
            self.service.shutdown().await?
        {
            anyhow::bail!("Home pool drain timed out with {remaining_leases} leases");
        }
        Ok(())
    }

    /// Finish interrupted Store fences before exposing the service. Use the
    /// same writer and blocking context as a live signed update.
    pub async fn reconcile_pending(&self) -> Result<()> {
        let guard = self.service.home.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || guard.host.try_disconnect(&[])).await?
    }
}

const MAX_CONFIG: u64 = 64 * 1024;
const LOCK: &str = ".netmap.lock";

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

// This crate has no direct libc dependency. Use only known Controller ABIs
// and refuse unsupported Unix targets instead of following links there.
// The flags are O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC respectively.
#[cfg(unix)]
fn secure_flags() -> Result<i32> {
    if cfg!(target_vendor = "apple") {
        Ok(0x100 | 0x4 | 0x1000000)
    } else if cfg!(all(
        target_os = "linux",
        any(target_arch = "aarch64", target_arch = "arm")
    )) {
        Ok(0x8000 | 0x800 | 0x80000)
    } else if cfg!(all(
        target_os = "linux",
        any(
            target_arch = "x86_64",
            target_arch = "x86",
            target_arch = "riscv64"
        )
    )) {
        Ok(0x20000 | 0x800 | 0x80000)
    } else {
        anyhow::bail!("unsupported Home admission file flags")
    }
}

pub(super) fn secure_open() -> Result<OpenOptions> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    options.custom_flags(secure_flags()?);
    Ok(options)
}

fn read_trusted_config(path: &Path, expected_owner_uid: Option<u32>) -> Result<Vec<u8>> {
    ensure!(
        path.is_absolute() && !path.components().any(|part| part == Component::ParentDir),
        "expected absolute Home config path without parent traversal"
    );
    #[cfg(unix)]
    if expected_owner_uid == Some(0) {
        let parent = path.parent().context("missing Home config parent")?;
        for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let meta = fs::symlink_metadata(dir)?;
            ensure!(
                meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
                "untrusted Home config ancestor"
            );
        }
    }
    #[cfg(not(unix))]
    let _ = expected_owner_uid;
    let file = secure_open()?.open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_CONFIG,
        "invalid Home config file"
    );
    #[cfg(unix)]
    ensure!(
        meta.mode() & 0o022 == 0 && expected_owner_uid.is_none_or(|uid| meta.uid() == uid),
        "untrusted Home config file"
    );
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_CONFIG as usize, "oversized Home config");
    Ok(bytes)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HomeAdmissionStartupConfig {
    schema: String,
    home_id: String,
    state_dir: PathBuf,
    daily_budget_cap_minor: i64,
    owner_keys: Vec<String>,
    netmap_verifier_keys: Vec<String>,
    #[serde(default)]
    pack_runtime: Option<PackRuntimeStartupConfig>,
    /// Records whether the ledger was restored; not a setting.
    #[serde(skip)]
    origins: Option<Arc<Origins>>,
    /// See [`Beside::sessions`].
    #[serde(skip)]
    sessions: Option<Hub>,
}

/// What a Home gets that is not in its configuration.
#[derive(Default)]
pub struct Beside {
    /// Records whether the ledger was restored.
    pub origins: Option<Arc<Origins>>,
    /// The Hub, if the Home runs the actors of its sessions.
    pub sessions: Option<Hub>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct PackRuntimeStartupConfig {
    workerd_binary: PathBuf,
    component_id: String,
    max_memory_mb: u32,
    policy_revision: String,
    #[serde(default)]
    first_party_digests: Vec<String>,
    /// Components beside the first, each with its own release and memory.
    #[serde(default)]
    components: Vec<PackComponentConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct PackComponentConfig {
    component_id: String,
    max_memory_mb: u32,
    #[serde(default)]
    first_party_digests: Vec<String>,
}

const RP_ID: &str = "cardea.stormbird.xyz";
const ORIGIN: &str = "https://cardea.stormbird.xyz";

struct StartupPins {
    owners: Vec<Vec<u8>>,
    keys: Vec<PublicKey>,
}

fn decode_pin(encoded: &str) -> Result<PublicKey> {
    decode_exact(encoded, PUBLIC_KEY_LEN)
        .and_then(|bytes| PublicKey::from_bytes(KeyAlg::Ed25519MlDsa65, &bytes))
        .map_err(|error| anyhow::anyhow!("invalid hybrid public key: {error:?}"))
}

fn check_cardea_pins(keys: &[PublicKey], profile: &Profile) -> Result<()> {
    ensure!(
        components_disjoint(
            keys.iter()
                .map(PublicKey::as_bytes)
                .chain(profile.all_public_key_bytes())
        ),
        "netmap key overlaps Cardea signing keys"
    );
    Ok(())
}

impl HomeAdmissionStartupConfig {
    fn pins(&self) -> Result<StartupPins> {
        ensure!(
            self.schema == CONFIG_SCHEMA,
            "unsupported Home admission schema"
        );
        ensure!(
            !self.home_id.is_empty()
                && self
                    .home_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && !matches!(self.home_id.as_str(), "." | ".." | "matrix.local-loopback"),
            "invalid Home ID"
        );
        ensure!(
            self.state_dir.is_absolute(),
            "expected absolute Home state directory"
        );
        ensure!(
            self.daily_budget_cap_minor > 0,
            "expected positive Home budget"
        );
        let owners = self
            .owner_keys
            .iter()
            .map(|key| URL_SAFE_NO_PAD.decode(key))
            .collect::<Result<Vec<_>, _>>()?;
        // Validate before creating anything in the state directory.
        OwnerKeyPins::new(RP_ID, ORIGIN, owners.clone())?;
        ensure!(
            (1..=2).contains(&self.netmap_verifier_keys.len()),
            "expected one or two netmap keys"
        );
        let keys = self
            .netmap_verifier_keys
            .iter()
            .map(|encoded| decode_pin(encoded))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            components_disjoint(keys.iter().map(PublicKey::as_bytes)),
            "overlapping netmap keys"
        );
        Ok(StartupPins { owners, keys })
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    schema: String,
    home_id: String,
    floors: NetmapFloorState,
    fenced_generations: BTreeMap<String, u64>,
    checksum: [u8; 32],
}

impl Snapshot {
    // Detect accidental corruption even when a changed digit still parses.
    // Backups leave this file out, so putting one back cannot lower a floor.
    fn checksum(&self) -> Result<[u8; 32]> {
        let bytes = serde_json::to_vec(&(
            &self.schema,
            &self.home_id,
            &self.floors,
            &self.fenced_generations,
        ))?;
        Ok(Sha256::digest(bytes).into())
    }
}

// Like the writer lease, explicitly release even if a concurrent workerd
// fork still holds a copy of the file description until exec.
struct FloorLease(File);

impl Drop for FloorLease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

struct FileNetmapFloorStore {
    directory: PathBuf,
    // Separate from the writer's directory lease. Hold across restore and
    // every rename, including the interval before SQLite takes its lease.
    _lease: FloorLease,
    current: Snapshot,
}

pub(super) fn create_private(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}

impl FileNetmapFloorStore {
    fn open(dir: &Path, home_id: &str) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let mut options = secure_open()?;
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let lease = options.open(dir.join(LOCK))?;
        ensure!(lease.metadata()?.is_file(), "invalid Home floor lease");
        lease
            .try_lock()
            .context("Home floor store already in use")?;
        let lease = FloorLease(lease);
        let path = dir.join(SNAPSHOT);
        let fresh = match fs::symlink_metadata(&path) {
            Ok(meta) => {
                ensure!(meta.is_file(), "expected regular Home floor file");
                false
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Self::prepare_fresh_directory(dir)?;
                true
            }
            Err(error) => return Err(error.into()),
        };
        let current = if fresh {
            Snapshot {
                schema: FLOOR_SCHEMA.into(),
                home_id: home_id.into(),
                floors: NetmapFloorState::default(),
                fenced_generations: BTreeMap::new(),
                checksum: [0; 32],
            }
        } else {
            let mut bytes = Vec::new();
            secure_open()?.open(path)?.read_to_end(&mut bytes)?;
            let saved: Snapshot = serde_json::from_slice(&bytes)?;
            ensure!(
                saved.schema == FLOOR_SCHEMA && saved.home_id == home_id,
                "incompatible Home floors"
            );
            // Only our canonical output is valid. This also catches missing
            // optional digest fields and duplicate revocation map keys.
            ensure!(
                saved.checksum == saved.checksum()? && serde_json::to_vec(&saved)? == bytes,
                "invalid Home floor encoding"
            );
            for (id, generation) in &saved.fenced_generations {
                ensure!(
                    *generation > 0 && saved.floors.revoked_generations.get(id) >= Some(generation),
                    "invalid fenced generation"
                );
            }
            saved
        };
        let mut store = Self {
            directory: dir.into(),
            _lease: lease,
            current,
        };
        if fresh {
            store.write_snapshot(store.current.clone())?;
        }
        Ok(store)
    }

    // Only the lease, interrupted atomic writes and the witness of the main
    // Store can predate the very first snapshot. Check the entire directory before removing anything.
    fn prepare_fresh_directory(dir: &Path) -> Result<()> {
        let mut stale = Vec::new();
        for entry in dir.read_dir()? {
            let entry = entry?;
            let name = entry.file_name();
            if name == LOCK {
                continue;
            }
            let regular = entry.file_type()?.is_file();
            if regular && name == file_origin::WITNESS && file_origin::precedes_home(dir)? {
                continue;
            }
            ensure!(
                regular
                    && name.to_str().is_some_and(|name| {
                        name.starts_with(".netmap-") && name.ends_with(".tmp")
                            || file_origin::is_partial_witness(name)
                    }),
                "missing Home floors in initialized directory"
            );
            stale.push(entry.path());
        }
        for path in stale {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    fn persist_floors(&mut self, next: &NetmapFloorState) -> Result<()> {
        let old = &self.current.floors;
        ensure!(
            next.highest_seq >= old.highest_seq
                && next.highest_observed_ms >= old.highest_observed_ms,
            "netmap floor regression"
        );
        for (id, generation) in &old.revoked_generations {
            ensure!(
                next.revoked_generations.get(id) >= Some(generation),
                "revocation floor regression"
            );
        }
        self.write_snapshot(Snapshot {
            floors: next.clone(),
            schema: self.current.schema.clone(),
            home_id: self.current.home_id.clone(),
            fenced_generations: self.current.fenced_generations.clone(),
            checksum: [0; 32],
        })
    }

    fn unfenced_targets(&self) -> Vec<(String, u64)> {
        self.current
            .floors
            .revoked_generations
            .iter()
            .filter(|(id, generation)| {
                **generation
                    > self
                        .current
                        .fenced_generations
                        .get(*id)
                        .copied()
                        .unwrap_or(0)
            })
            .map(|(id, generation)| (id.clone(), *generation))
            .collect()
    }

    fn mark_fenced(&mut self, targets: &[(String, u64)]) -> Result<()> {
        let mut next = self.current.clone();
        for (id, generation) in targets {
            ensure!(
                *generation > 0
                    && next.fenced_generations.get(id) <= Some(generation)
                    && next.floors.revoked_generations.get(id) >= Some(generation),
                "invalid fence advancement"
            );
            next.fenced_generations.insert(id.clone(), *generation);
        }
        self.write_snapshot(next)
    }

    fn write_snapshot(&mut self, mut next: Snapshot) -> Result<()> {
        next.checksum = next.checksum()?;
        let dir = File::open(&self.directory)?;
        let tmp = self
            .directory
            .join(format!(".netmap-{:032x}.tmp", rand::random::<u128>()));
        let mut file = create_private(&tmp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(&next)?)?;
            file.sync_all()?;
            fs::rename(&tmp, self.directory.join(SNAPSHOT))?;
            // Until rename a failed write leaves the old targets pending.
            // After rename retain the higher bounds even if directory sync fails.
            self.current = next;
            dir.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NetmapJwsHeader {
    alg: String,
    kid: String,
    typ: String,
}

fn verify_netmap_jws(
    signed_netmap: &str,
    keys: &[PublicKey],
) -> Result<Vec<u8>, NetmapVerifyError> {
    if signed_netmap.len() > MAX_NETMAP_JWS_LEN {
        tracing::debug!(
            len = signed_netmap.len(),
            max = MAX_NETMAP_JWS_LEN,
            "Rejected oversized Home netmap JWS"
        );
        return Err(NetmapVerifyError::PayloadTooLarge);
    }
    let mut parts = signed_netmap.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        tracing::debug!("Rejected malformed Home netmap JWS framing");
        return Err(NetmapVerifyError::InvalidSignature);
    };
    let header_bytes = URL_SAFE_NO_PAD.decode(h).map_err(|error| {
        tracing::debug!(%error, "Rejected Home netmap JWS header base64url");
        NetmapVerifyError::InvalidSignature
    })?;
    let header: NetmapJwsHeader = serde_json::from_slice(&header_bytes).map_err(|error| {
        tracing::debug!(%error, "Rejected Home netmap JWS header JSON");
        NetmapVerifyError::InvalidSignature
    })?;
    let alg = KeyAlg::from_jose(&header.alg).map_err(|error| {
        tracing::debug!(error = ?error, "Rejected Home netmap JWS algorithm");
        NetmapVerifyError::InvalidSignature
    })?;
    if header.typ != NETMAP_JWS_TYP {
        tracing::debug!(typ = %header.typ, "Rejected Home netmap JWS typ");
        return Err(NetmapVerifyError::InvalidSignature);
    }
    let sig = decode_exact(s, alg.signature_len()).map_err(|error| {
        tracing::debug!(error = ?error, "Rejected Home netmap JWS signature encoding");
        NetmapVerifyError::InvalidSignature
    })?;
    let payload = URL_SAFE_NO_PAD.decode(p).map_err(|error| {
        tracing::debug!(%error, "Rejected Home netmap JWS payload base64url");
        NetmapVerifyError::InvalidSignature
    })?;
    let Some(key) = keys
        .iter()
        .find(|k| k.alg() == alg && k.key_id() == header.kid)
    else {
        tracing::debug!(kid = %header.kid, "Rejected Home netmap JWS unknown kid");
        return Err(NetmapVerifyError::InvalidSignature);
    };
    key.verify(
        HybridContext::Jws,
        &signed_netmap.as_bytes()[..h.len() + 1 + p.len()],
        &sig,
    )
    .map_err(|error| {
        tracing::debug!(error = ?error, "Rejected Home netmap JWS hybrid signature");
        NetmapVerifyError::InvalidSignature
    })?;
    Ok(payload)
}

fn verify_netmap(signed_netmap: &str, keys: &[PublicKey]) -> Result<Netmap, NetmapVerifyError> {
    let payload = verify_netmap_jws(signed_netmap, keys)?;
    if payload.starts_with(b"\xef\xbb\xbf") {
        tracing::debug!("Rejected UTF-8 BOM in signed Home netmap");
        return Err(NetmapVerifyError::InvalidPayload);
    }
    serde_json::from_slice::<Netmap>(&payload).map_err(|error| {
        tracing::debug!(%error, "Rejected signed Home netmap payload");
        NetmapVerifyError::InvalidPayload
    })
}

#[cfg(any(test, feature = "test-support"))]
pub mod netmap_fixture {
    use super::*;
    use cardea_core::kernel_v4::hybrid::{SEED_LEN, SigningKey, sign_jws};

    fn key() -> SigningKey {
        SigningKey::from_seed(&[42; SEED_LEN])
    }

    pub fn pin() -> String {
        URL_SAFE_NO_PAD.encode(key().public_key())
    }

    #[cfg(test)]
    pub(crate) fn verify(token: &str) -> Result<Netmap, NetmapVerifyError> {
        verify_netmap(token, &[decode_pin(&pin()).unwrap()])
    }

    pub fn sign(payload: &[u8]) -> String {
        sign_jws(&key(), NETMAP_JWS_TYP, payload, &[0; 32])
    }
}

struct PinnedHomeAdmissionHost {
    keys: Vec<PublicKey>,
    floors: Mutex<FileNetmapFloorStore>,
    on_disconnect: Disconnect,
}

impl HomeAdmissionHost for PinnedHomeAdmissionHost {
    fn verify_signed_netmap(&self, signed_netmap: &str) -> Result<Netmap, NetmapVerifyError> {
        verify_netmap(signed_netmap, &self.keys)
    }

    fn persist_floors(&self, floors: &NetmapFloorState) -> Result<()> {
        self.floors.lock().persist_floors(floors)
    }

    fn disconnect(&self, revoked: &[String]) {
        if let Err(error) = self.try_disconnect(revoked) {
            tracing::error!(%error, "Home peer fencing failed");
        }
    }

    fn try_disconnect(&self, revoked: &[String]) -> Result<()> {
        // Compare durable generations even on replay, where no revocation
        // is new to the verifier. Never hold the floor lock across Store I/O.
        let (targets, ids) = {
            let store = self.floors.lock();
            let targets = store.unfenced_targets();
            let mut ids: BTreeSet<_> = targets.iter().map(|(id, _)| id.clone()).collect();
            ids.extend(
                revoked
                    .iter()
                    .filter(|id| !store.current.floors.revoked_generations.contains_key(*id))
                    .cloned(),
            );
            (targets, ids.into_iter().collect::<Vec<_>>())
        };
        if !ids.is_empty() {
            tracing::info!(revoked = ?ids, "Fencing revoked Home peers");
            (self.on_disconnect)(&ids)?;
            if !targets.is_empty() {
                self.floors.lock().mark_fenced(&targets)?;
            }
        }
        Ok(())
    }
}

struct HomeParts {
    writer: HomeWriter,
    admission: TurnAdmission,
    settings: HomeAdmissionConfig,
    host: Arc<PinnedHomeAdmissionHost>,
    sessions: Option<Hub>,
}

/// Add the actors that every Home has, and offer all of them to the Controller.
fn with_own_actors<B: PoolBackend, E: ActorPackExecutor + 'static>(
    runtime: ActorRuntimeHost<B, E>,
    settings: HomeAdmissionConfig,
    host: Arc<PinnedHomeAdmissionHost>,
    sessions: Option<Hub>,
) -> Result<(Arc<ActorRuntimeHost<B, E>>, HomeAdmissionHttpService)> {
    let library = LibraryActor::default();
    let drafts = library.0.clone();
    let calls = CallActor::default();
    let mut runtime = runtime
        .with_rust_actor(PrincipalActor)
        .with_rust_actor(CatalogActor)
        .with_rust_actor(library)
        .with_rust_actor(NoticeActor)
        .with_rust_actor(calls.clone())
        .with_rust_actor(ApprovalActor)
        .with_rust_actor(TaskActor);
    let runs_sessions = sessions.is_some();
    if let Some(hub) = sessions {
        let actor = SessionActor::new(runtime.cas().clone()).shown_in(hub);
        runtime = runtime.with_rust_actor(actor);
    }
    let (runtime, scope) = (Arc::new(runtime), settings.home_id.clone());
    let mut service = HomeAdmissionHttpService::from_actor_host(runtime.clone(), settings, host)?;
    service.drafts = drafts;
    service.call_outbox = calls.0;
    if runs_sessions {
        service.sessions = Some(Arc::new(Service::new(runtime.clone(), scope)));
    }
    Ok((runtime, service))
}

fn open_parts(
    config: HomeAdmissionStartupConfig,
    StartupPins { owners, keys }: StartupPins,
    on_disconnect: Disconnect,
) -> Result<HomeParts> {
    let store = FileNetmapFloorStore::open(&config.state_dir, &config.home_id)?;
    let floors = store.current.floors.clone();
    let revoked = floors
        .revoked_generations
        .iter()
        .filter(|(id, generation)| {
            !id.is_empty() && id.as_str() != "matrix.local-loopback" && **generation > 0
        })
        .map(|(id, generation)| (id.as_str(), i64::try_from(*generation).unwrap_or(i64::MAX)))
        .collect::<Vec<_>>();
    let settings = HomeAdmissionConfig {
        home_id: config.home_id,
        role: NodeRole::SessionHome,
        daily_budget_cap_minor: config.daily_budget_cap_minor,
        wal_cap_frames: DEFAULT_WAL_CAP_FRAMES,
    };
    let startup = epoch_record::startup(&config.state_dir, &settings.home_id)?;
    let writer = HomeWriter::open_observed(
        &config.state_dir,
        settings.daily_budget_cap_minor,
        settings.wal_cap_frames,
        startup,
        RecoveryEvidence {
            deleted: &[],
            revoked: &revoked,
        },
        config.origins.as_deref(),
    )?;
    epoch_record::record(&config.state_dir, &settings.home_id, writer.epoch()?)?;
    let host = Arc::new(PinnedHomeAdmissionHost {
        keys,
        floors: Mutex::new(store),
        on_disconnect,
    });
    let storage = host.clone();
    let admission = TurnAdmission::new(RP_ID, ORIGIN, owners, floors, move |next| {
        storage.persist_floors(next)
    })?;
    Ok(HomeParts {
        writer,
        admission,
        settings,
        host,
        sessions: config.sessions,
    })
}

fn open_fixed<B: PoolBackend, E: ActorPackExecutor + 'static>(
    config: HomeAdmissionStartupConfig,
    pins: StartupPins,
    on_disconnect: Disconnect,
    backend: B,
    max_memory_mb: u32,
    executor: E,
) -> Result<OpenedHomeAdmission<B, E>> {
    ensure!(
        config.pack_runtime.is_none(),
        "pack_runtime requires deploy authentication"
    );
    let HomeParts {
        writer,
        admission,
        settings,
        host,
        sessions,
    } = open_parts(config, pins, on_disconnect)?;
    #[cfg(all(test, target_os = "linux"))]
    let checkpoints = writer.checkpoints().clone();
    let runtime = ActorRuntimeHost::new(writer, admission, backend, max_memory_mb, executor);
    let (runtime, service) = with_own_actors(runtime, settings, host, sessions)?;
    Ok(OpenedHomeAdmission {
        runtime: Some(Arc::downgrade(&runtime)),
        #[cfg(all(test, target_os = "linux"))]
        worker: None,
        #[cfg(all(test, target_os = "linux"))]
        checkpoints,
        service: Arc::new(service),
    })
}

/// Integration supplies the trusted executor and promotes a generation on
/// the returned runtime after reconciling pending peer fences.
pub async fn open_with_pool<B: PoolBackend, E: ActorPackExecutor + 'static>(
    path: &Path,
    on_disconnect: Disconnect,
    backend: B,
    max_memory_mb: u32,
    executor: E,
) -> Result<OpenedHomeAdmission<B, E>> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let config: HomeAdmissionStartupConfig =
            serde_json::from_slice(&read_trusted_config(&path, Some(0))?)?;
        let pins = config.pins()?;
        open_fixed(
            config,
            pins,
            on_disconnect,
            backend,
            max_memory_mb,
            executor,
        )
    })
    .await?
}

pub async fn open_from_config_file(
    path: &Path,
    on_disconnect: Disconnect,
) -> Result<OpenedHomeAdmission> {
    open_from_config_file_with_cardea(path, on_disconnect, None, Beside::default()).await
}

pub async fn open_from_config_file_with_cardea(
    path: &Path,
    on_disconnect: Disconnect,
    cardea: Option<(Arc<OidcProvider>, Store)>,
    beside: Beside,
) -> Result<OpenedHomeAdmission> {
    let path = path.to_owned();
    let bytes = tokio::task::spawn_blocking(move || read_trusted_config(&path, Some(0))).await??;
    let provider = cardea.as_ref().map(|(provider, _)| provider.clone());
    open_config_beside(
        &bytes,
        on_disconnect,
        Some(0),
        provider.as_deref().and_then(OidcProvider::v4),
        cardea_auth(cardea),
        beside,
    )
    .await
}

fn cardea_auth(
    cardea: Option<(Arc<OidcProvider>, Store)>,
) -> impl FnOnce(&str) -> Result<(ReceiptProfile, CardeaV4DeployConsumeClient)> {
    move |revision| {
        let (provider, store) = cardea.context("pack_runtime requires Cardea v4 and Store")?;
        let profile = provider
            .v4()
            .context("pack_runtime requires Cardea v4")?
            .receipt_profile(revision);
        Ok((profile, CardeaV4DeployConsumeClient::new(provider, store)?))
    }
}

#[cfg(any(test, feature = "test-support"))]
pub async fn open_from_config_json(
    bytes: &[u8],
    on_disconnect: Disconnect,
) -> Result<OpenedHomeAdmission> {
    open_config(bytes, on_disconnect, None, None, cardea_auth(None), None).await
}

/// As in a release that runs the actors of sessions.
#[cfg(any(test, feature = "test-support"))]
pub async fn open_with_sessions(
    bytes: &[u8],
    on_disconnect: Disconnect,
    hub: Hub,
) -> Result<OpenedHomeAdmission> {
    let beside = Beside {
        sessions: Some(hub),
        ..Beside::default()
    };
    open_config_beside(bytes, on_disconnect, None, None, cardea_auth(None), beside).await
}

#[cfg(any(test, feature = "test-support"))]
pub async fn open_from_config_json_with_deploy<C: DeployConsumeClient + 'static>(
    bytes: &[u8],
    on_disconnect: Disconnect,
    auth: impl FnOnce(&str) -> Result<(ReceiptProfile, C)>,
) -> Result<OpenedHomeAdmission> {
    open_config(bytes, on_disconnect, None, None, auth, None).await
}

#[cfg(any(test, feature = "test-support"))]
async fn open_config<C: DeployConsumeClient + 'static>(
    bytes: &[u8],
    on_disconnect: Disconnect,
    expected_owner_uid: Option<u32>,
    profile: Option<&Profile>,
    auth: impl FnOnce(&str) -> Result<(ReceiptProfile, C)>,
    origins: Option<Arc<Origins>>,
) -> Result<OpenedHomeAdmission> {
    let beside = Beside {
        origins,
        sessions: None,
    };
    open_config_beside(
        bytes,
        on_disconnect,
        expected_owner_uid,
        profile,
        auth,
        beside,
    )
    .await
}

async fn open_config_beside<C: DeployConsumeClient + 'static>(
    bytes: &[u8],
    on_disconnect: Disconnect,
    expected_owner_uid: Option<u32>,
    profile: Option<&Profile>,
    auth: impl FnOnce(&str) -> Result<(ReceiptProfile, C)>,
    beside: Beside,
) -> Result<OpenedHomeAdmission> {
    let mut config: HomeAdmissionStartupConfig = serde_json::from_slice(bytes)?;
    config.origins = beside.origins;
    config.sessions = beside.sessions;
    let pins = config.pins()?;
    if let Some(profile) = profile {
        check_cardea_pins(&pins.keys, profile)?;
    }
    let Some(cfg) = config.pack_runtime.take() else {
        return tokio::task::spawn_blocking(move || {
            open_fixed(
                config,
                pins,
                on_disconnect,
                NoPackPoolBackend,
                0,
                ProposalExecutor,
            )
        })
        .await?;
    };
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (cfg, auth, expected_owner_uid);
        anyhow::bail!("pack_runtime is only supported on Linux")
    }
    #[cfg(target_os = "linux")]
    {
        use matrix_codeact_runtime::bluegreen_pool::SystemMultithreadProbe;
        let cfg = tokio::task::spawn_blocking(move || cfg.validate(expected_owner_uid)).await??;
        let (profile, client) = auth(&cfg.policy_revision)?;
        cfg.validate_profile(&profile)?;
        ensure!(
            components_disjoint(
                pins.keys
                    .iter()
                    .chain([&profile.public_key])
                    .map(PublicKey::as_bytes)
            ),
            "netmap key overlaps deployment receipt key"
        );
        let probe = SystemMultithreadProbe::new(&cfg.workerd_binary).await?;
        ensure!(
            probe.supports_multithreaded(),
            "workerd requires --multithreaded"
        );
        let handle = tokio::runtime::Handle::current();
        let home_id = config.home_id.clone();
        let (opened, deployers) = tokio::task::spawn_blocking(move || {
            let dir = config.state_dir.clone();
            let parts = open_parts(config, pins, on_disconnect)?;
            cfg.open_live(parts, &dir, probe, handle, (profile, client))
        })
        .await??;
        // One component's failed recovery leaves the others running.
        for deployer in &deployers {
            let component_id = &deployer.component_id;
            match deployer
                .activator
                .restore_accepted_pack(&home_id, component_id, deployer.pool.clone())
                .await
            {
                Ok(Some(_)) => {
                    tracing::info!(%home_id, %component_id, "Restored accepted Home Pack");
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%home_id, %component_id, %error, "Home Pack recovery failed, keeping deployment available");
                }
            }
        }
        opened.service.home.lock().await.deployers = deployers
            .into_iter()
            .map(|deployer| Arc::new(deployer) as Arc<dyn super::backend::PackDeployer>)
            .collect();
        Ok(opened)
    }
}

#[cfg(target_os = "linux")]
type LiveDeployer = super::backend::LivePackDeployer<
    Arc<matrix_codeact_runtime::bluegreen_pool::SystemWorkerdSpawner>,
>;

#[cfg(target_os = "linux")]
impl PackRuntimeStartupConfig {
    /// Every component's name, memory limit and trusted digests.
    fn components(&self) -> impl Iterator<Item = (&str, u32, &[String])> {
        let first = (
            self.component_id.as_str(),
            self.max_memory_mb,
            self.first_party_digests.as_slice(),
        );
        std::iter::once(first).chain(self.components.iter().map(|c| {
            (
                c.component_id.as_str(),
                c.max_memory_mb,
                c.first_party_digests.as_slice(),
            )
        }))
    }

    fn validate(mut self, expected_owner_uid: Option<u32>) -> Result<Self> {
        ensure!(
            !self.policy_revision.is_empty()
                && self.policy_revision.trim() == self.policy_revision
                && !self.policy_revision.contains(char::is_control),
            "invalid Pack policy revision"
        );
        let mut names = BTreeSet::new();
        for (component_id, max_memory_mb, digests) in self.components() {
            ensure!(
                !component_id.is_empty()
                    && !matches!(component_id, "." | "..")
                    && component_id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    && names.insert(component_id),
                "invalid or duplicate Pack component"
            );
            ensure!(
                (1..=3584).contains(&max_memory_mb),
                "invalid Pack memory limit"
            );
            let mut seen = BTreeSet::new();
            for digest in digests {
                ensure!(
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                        && seen.insert(digest),
                    "invalid or duplicate first-party digest"
                );
            }
        }
        ensure!(
            self.workerd_binary.is_absolute()
                && !self
                    .workerd_binary
                    .components()
                    .any(|p| p == Component::ParentDir),
            "invalid workerd path"
        );
        self.workerd_binary = self.workerd_binary.canonicalize()?;
        let meta = self.workerd_binary.metadata()?;
        ensure!(
            meta.is_file()
                && meta.mode() & 0o111 != 0
                && meta.mode() & 0o022 == 0
                && expected_owner_uid.is_none_or(|uid| meta.uid() == uid),
            "untrusted workerd binary"
        );
        Ok(self)
    }

    fn validate_profile(&self, profile: &ReceiptProfile) -> Result<()> {
        ensure!(
            profile.policy_revision == self.policy_revision,
            "wrong deployment policy revision"
        );
        // The gate owns its profile. Validate a copy before opening any durable store.
        matrix_server_auth::deploy_approval::DeployApprovalGate::new(ReceiptProfile {
            application_id: profile.application_id.clone(),
            audience: profile.audience.clone(),
            subject: profile.subject.clone(),
            policy_revision: profile.policy_revision.clone(),
            kid: profile.kid.clone(),
            public_key: profile.public_key.clone(),
            ..*profile
        })?;
        Ok(())
    }

    fn open_live(
        self,
        parts: HomeParts,
        dir: &Path,
        probe: matrix_codeact_runtime::bluegreen_pool::SystemMultithreadProbe,
        handle: tokio::runtime::Handle,
        (profile, client): (ReceiptProfile, impl DeployConsumeClient + 'static),
    ) -> Result<(OpenedHomeAdmission, Vec<LiveDeployer>)> {
        use crate::{
            actor_runtime::WorkerdActorPackExecutor,
            deploy_activator::{DeployActivator, DeployPool, LocalPackDeployHost, PackProvenance},
        };
        use matrix_codeact_runtime::bluegreen_pool::SystemWorkerdSpawner;
        let HomeParts {
            writer,
            admission,
            settings,
            host,
            sessions,
        } = parts;
        #[cfg(test)]
        let checkpoints = writer.checkpoints().clone();
        let spawner = Arc::new(SystemWorkerdSpawner::new(probe, Default::default()));
        let pools: Vec<_> = self
            .components()
            .map(|(name, memory, _)| (name, DeployPool::new(spawner.clone(), memory)))
            .collect();
        let local_host = LocalPackDeployHost::new(
            Arc::new(writer.cas().clone()),
            spawner.clone(),
            handle,
            dir.join("packs"),
            PackProvenance {
                // A digest covers the component its artifact names.
                first_party_digests: self
                    .components()
                    .flat_map(|(_, _, digests)| digests.iter().cloned())
                    .collect(),
            },
        );
        let activator = Arc::new(DeployActivator::open(
            dir.join("deploy"),
            profile,
            local_host,
            client,
        )?);
        #[cfg(test)]
        let worker = Some(tests::LiveWorker {
            pool: pools[0].1.clone(),
            spawner: spawner.clone(),
        });
        let runtime = ActorRuntimeHost::with_deploy_pools(
            writer,
            admission,
            pools.iter().map(|(name, pool)| (*name, pool.as_ref())),
            WorkerdActorPackExecutor::new(spawner),
        );
        let (_, service) = with_own_actors(runtime, settings, host, sessions)?;
        let deployers = pools
            .into_iter()
            .map(|(name, pool)| LiveDeployer {
                component_id: name.into(),
                pool,
                activator: activator.clone(),
            })
            .collect();
        let opened = OpenedHomeAdmission {
            runtime: None,
            #[cfg(test)]
            checkpoints,
            #[cfg(test)]
            worker,
            service: Arc::new(service),
        };
        Ok((opened, deployers))
    }
}

#[cfg(test)]
#[path = "startup_tests.rs"]
pub(crate) mod tests;
