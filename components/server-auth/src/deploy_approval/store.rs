//! Single-writer, atomic deployment snapshot in a trusted host directory.
use super::*;
use receipt::encoded_id;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(remote = "PackOrigin", rename_all = "snake_case")]
pub(super) enum Origin {
    FirstParty,
    ThirdParty,
}
#[derive(Serialize, Deserialize)]
#[serde(remote = "PackKind", rename_all = "snake_case")]
pub(super) enum Kind {
    TypeScriptActor,
    Other,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fence {
    receipt_id: String,
    intent_id: String,
    request_id: String,
    action_digest: String,
    expires_at: i64,
    consumed_at_ms: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    accepted: Vec<AcceptedReleaseRecord>,
    consumed: Vec<Fence>,
}

impl Snapshot {
    fn validate(&self) -> io::Result<()> {
        let mut targets = BTreeSet::new();
        let mut ids = BTreeSet::new();
        if self.version != 1
            || self.accepted.iter().any(|r| {
                !targets.insert((&r.target_host_id, &r.component_id))
                    || validate_release(
                        &r.target_host_id,
                        &r.component_id,
                        &r.artifact_digest,
                        &r.manifest,
                    )
                    .is_err()
            })
            || self.consumed.iter().any(|c| {
                !encoded_id(&c.receipt_id, 16)
                    || !ids.insert(&c.receipt_id)
                    || !encoded_id(&c.intent_id, 16)
                    || !encoded_id(&c.request_id, 32)
                    || !encoded_id(&c.action_digest, 32)
                    || c.consumed_at_ms < 0
                    || c.consumed_at_ms / 1000 >= c.expires_at
            })
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}

pub trait DeployApprovalStore {
    fn restore(&self, profile: ReceiptProfile) -> Result<DeployApprovalGate, DeployApprovalError>;
    /// Reserve before contacting Cardea. Even an uncertain result is terminal.
    fn fence(&mut self, c: &Consumption, now_ms: i64) -> io::Result<()>;
    fn accept(&mut self, record: &AcceptedReleaseRecord) -> io::Result<()>;
}

pub struct FileDeployApprovalStore {
    path: PathBuf,
    _lock: File,
    snapshot: Snapshot,
    poisoned: bool,
}

fn create(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.write(true).create_new(true).open(path)
}

impl FileDeployApprovalStore {
    /// The sibling lock survives snapshot replacement. Its presence also
    /// distinguishes a lost snapshot from a new installation.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let lock_path = path.with_added_extension("lock");
        let (lock, new) = match create(&lock_path) {
            Ok(f) => (f, true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                (OpenOptions::new().write(true).open(lock_path)?, false)
            }
            Err(e) => return Err(e),
        };
        lock.try_lock()?;
        let (snapshot, initialize) = match fs::read(&path) {
            Ok(bytes) => (serde_json::from_slice::<Snapshot>(&bytes)?, false),
            Err(e) if new && e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => (
                Snapshot {
                    version: 1,
                    accepted: vec![],
                    consumed: vec![],
                },
                true,
            ),
            Err(e) => return Err(e),
        };
        snapshot.validate()?;
        let mut store = Self {
            path,
            _lock: lock,
            snapshot,
            poisoned: false,
        };
        if initialize {
            store.persist()?;
        }
        Ok(store)
    }

    fn persist(&mut self) -> io::Result<()> {
        if self.poisoned {
            return Err(io::Error::other("reopen deployment state"));
        }
        self.poisoned = true;
        self.snapshot.validate()?;
        let temp = self
            .path
            .with_added_extension(format!("tmp-{:032x}", rand::random::<u128>()));
        let mut file = create(&temp)?;
        let mut write = || -> io::Result<()> {
            file.write_all(&serde_json::to_vec(&self.snapshot)?)?;
            file.sync_all()?;
            fs::rename(&temp, &self.path)?;
            File::open(self.path.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()
        };
        if let Err(error) = write() {
            let _ = fs::remove_file(temp);
            return Err(error);
        }
        self.poisoned = false;
        Ok(())
    }

    pub fn requires_reopen(&self) -> bool {
        self.poisoned
    }
}

impl DeployApprovalStore for FileDeployApprovalStore {
    fn restore(&self, profile: ReceiptProfile) -> Result<DeployApprovalGate, DeployApprovalError> {
        if self.poisoned {
            return Err(DeployApprovalError::PersistenceFailed);
        }
        DeployApprovalGate::with_state(
            profile,
            self.snapshot.accepted.clone(),
            self.snapshot.consumed.iter().map(|f| f.receipt_id.clone()),
        )
    }
    fn fence(&mut self, c: &Consumption, now_ms: i64) -> io::Result<()> {
        if self
            .snapshot
            .consumed
            .iter()
            .any(|f| f.receipt_id == c.receipt_id)
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.snapshot.consumed.push(Fence {
            receipt_id: c.receipt_id.clone(),
            intent_id: c.intent_id.clone(),
            request_id: c.request_id.clone(),
            action_digest: c.action_digest.clone(),
            expires_at: c.expires_at,
            consumed_at_ms: now_ms,
        });
        self.persist()
    }
    fn accept(&mut self, record: &AcceptedReleaseRecord) -> io::Result<()> {
        self.snapshot.accepted.retain(|r| {
            r.target_host_id != record.target_host_id || r.component_id != record.component_id
        });
        self.snapshot.accepted.push(record.clone());
        self.persist()
    }
}
