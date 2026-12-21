//! Opt-in SessionHome startup. Pins use unpadded base64url, with P-256 DER
//! SPKI for WebAuthn and raw Ed25519 public keys for Cardea.
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    HomeAdmissionConfig, HomeAdmissionHost, HomeAdmissionHttpService, Netmap, NetmapFloorState,
    OwnerKeyPins, RecoveryEvidence, Startup,
};
use crate::{home_admission::NodeRole, oidc::cardea_v4::validate_ed25519_public_key};

const CONFIG_SCHEMA: &str = "dravengarden.matrix.home-admission/v1";
const FLOOR_SCHEMA: &str = "dravengarden.matrix.netmap-floors/v1";
const SNAPSHOT: &str = "netmap-floors.json";

type Disconnect = Arc<dyn Fn(&[String]) + Send + Sync>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HomeAdmissionStartupConfig {
    schema: String,
    home_id: String,
    state_dir: PathBuf,
    daily_budget_cap_minor: i64,
    owner_keys: Vec<String>,
    netmap_verifier_keys: Vec<String>,
}

impl HomeAdmissionStartupConfig {
    fn pins(&self) -> Result<(OwnerKeyPins, Vec<[u8; 32]>)> {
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
        let owners = OwnerKeyPins::new(
            "cardea.stormbird.xyz",
            "https://cardea.stormbird.xyz",
            self.owner_keys
                .iter()
                .map(|key| URL_SAFE_NO_PAD.decode(key))
                .collect::<Result<_, _>>()?,
        )?;
        ensure!(
            (1..=2).contains(&self.netmap_verifier_keys.len()),
            "expected one or two netmap keys"
        );
        let mut keys = Vec::new();
        for encoded in &self.netmap_verifier_keys {
            let key = URL_SAFE_NO_PAD
                .decode(encoded)?
                .try_into()
                .ok()
                .context("expected Ed25519 netmap key")?;
            validate_ed25519_public_key(&key)?;
            ensure!(!keys.contains(&key), "duplicate netmap key");
            keys.push(key);
        }
        Ok((owners, keys))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    schema: String,
    home_id: String,
    floors: NetmapFloorState,
    checksum: [u8; 32],
}

impl Snapshot {
    // Detect accidental corruption even when a changed digit still parses.
    // The state directory itself must remain outside backup rollback.
    fn checksum(&self) -> Result<[u8; 32]> {
        let bytes = serde_json::to_vec(&(&self.schema, &self.home_id, &self.floors))?;
        Ok(Sha256::digest(bytes).into())
    }
}

struct FileNetmapFloorStore {
    directory: PathBuf,
    // Separate from the writer's directory lease. Hold across restore and
    // every rename, including the interval before SQLite takes its lease.
    _lease: File,
    current: Snapshot,
}

fn create_private(path: &Path) -> Result<File> {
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
        let lock = dir.join(".netmap.lock");
        let fresh = dir.read_dir()?.next().is_none();
        let lease = if fresh {
            create_private(&lock)?
        } else {
            File::open(&lock).context("missing Home floor lease")?
        };
        lease
            .try_lock()
            .context("Home floor store already in use")?;
        let current = if fresh {
            Snapshot {
                schema: FLOOR_SCHEMA.into(),
                home_id: home_id.into(),
                floors: NetmapFloorState::default(),
                checksum: [0; 32],
            }
        } else {
            let path = dir.join(SNAPSHOT);
            ensure!(
                path.symlink_metadata()?.is_file(),
                "expected regular Home floor file"
            );
            let bytes = fs::read(path)?;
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
            saved
        };
        let mut store = Self {
            directory: dir.into(),
            _lease: lease,
            current,
        };
        if fresh {
            store.write_snapshot()?;
        }
        Ok(store)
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
        // Retain the higher bound even on ambiguous directory sync failure.
        self.current.floors.clone_from(next);
        self.write_snapshot()
    }

    fn write_snapshot(&mut self) -> Result<()> {
        self.current.checksum = self.current.checksum()?;
        let dir = File::open(&self.directory)?;
        let tmp = self
            .directory
            .join(format!(".netmap-{:032x}.tmp", rand::random::<u128>()));
        let mut file = create_private(&tmp)?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(&self.current)?)?;
            file.sync_all()?;
            fs::rename(&tmp, self.directory.join(SNAPSHOT))?;
            dir.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

struct PinnedHomeAdmissionHost {
    keys: Vec<[u8; 32]>,
    floors: Mutex<FileNetmapFloorStore>,
    on_disconnect: Disconnect,
}

impl HomeAdmissionHost for PinnedHomeAdmissionHost {
    fn verify_signature(&self, netmap: &Netmap, signature: &[u8]) -> bool {
        // Use exactly the compact typed JSON consumed by netmap::map_digest.
        let (Ok(input), Ok(signature)) = (serde_json::to_vec(netmap), signature.try_into()) else {
            return false;
        };
        self.keys.iter().any(|key| {
            validate_ed25519_public_key(key)
                .is_ok_and(|pin| pin.verify_strict(&input, &signature).is_ok())
        })
    }

    fn persist_floors(&self, floors: &NetmapFloorState) -> Result<()> {
        self.floors.lock().persist_floors(floors)
    }

    fn disconnect(&self, revoked: &[String]) {
        if !revoked.is_empty() {
            tracing::info!(?revoked, "Fencing revoked Home peers");
            (self.on_disconnect)(revoked);
        }
    }
}

pub async fn open_from_config_file(
    path: &Path,
    on_disconnect: Disconnect,
) -> Result<Arc<HomeAdmissionHttpService>> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let config: HomeAdmissionStartupConfig = serde_json::from_slice(&fs::read(path)?)?;
        let (owners, keys) = config.pins()?;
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
        let service = HomeAdmissionHttpService::open_blocking(
            HomeAdmissionConfig {
                home_id: config.home_id,
                role: NodeRole::SessionHome,
                daily_budget_cap_minor: config.daily_budget_cap_minor,
                wal_cap_frames: 1024,
            },
            &config.state_dir,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &revoked,
            },
            owners,
            store.current.floors.clone(),
            Arc::new(PinnedHomeAdmissionHost {
                keys,
                floors: Mutex::new(store),
                on_disconnect,
            }),
        )?;
        Ok(Arc::new(service))
    })
    .await?
}

#[cfg(test)]
#[path = "startup_tests.rs"]
mod tests;
