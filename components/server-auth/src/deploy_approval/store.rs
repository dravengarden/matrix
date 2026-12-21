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

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(deny_unknown_fields)]
enum Phase {
    Prepared,
    Confirmed { consume_until: i64 },
    Started,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fence {
    receipt_id: String,
    intent_id: String,
    request_id: String,
    action_digest: String,
    approved_digest: String,
    expected_revision: i64,
    phase: Phase,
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
        let invalid = io::ErrorKind::InvalidData;
        if self.version != 1 {
            return Err(invalid.into());
        }
        for r in &self.accepted {
            if !targets.insert((&r.target_host_id, &r.component_id))
                || validate_release(
                    &r.target_host_id,
                    &r.component_id,
                    &r.artifact_digest,
                    &r.manifest,
                )
                .is_err()
            {
                return Err(invalid.into());
            }
        }
        for c in &self.consumed {
            if !encoded_id(&c.receipt_id, 16)
                || !ids.insert(&c.receipt_id)
                || !encoded_id(&c.intent_id, 16)
                || !encoded_id(&c.request_id, 32)
                || !encoded_id(&c.action_digest, 32)
                || !encoded_id(&c.approved_digest, 32)
                || c.expected_revision < 0
                || c.expected_revision.checked_add(2).is_none()
                || matches!(c.phase, Phase::Confirmed { consume_until } if consume_until != c.expires_at)
                || c.consumed_at_ms < 0
                || c.consumed_at_ms / 1000 >= c.expires_at
            {
                return Err(invalid.into());
            }
        }
        Ok(())
    }
}

pub trait DeployApprovalStore {
    fn restore(&self, profile: ReceiptProfile) -> Result<DeployApprovalGate, DeployApprovalError>;
    /// Reserve before contacting Cardea. Only matching reconciliation can resume.
    fn fence(&mut self, c: &Consumption, now_ms: i64) -> io::Result<()>;
    fn accept(&mut self, record: &AcceptedReleaseRecord) -> io::Result<()>;
}

pub struct FileDeployApprovalStore {
    path: PathBuf,
    lock: File,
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
    /// Only mark the stable lock inode after the first durable snapshot.
    /// An interrupted initialization can leave an empty lock behind.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let lock_path = path.with_added_extension("lock");
        let lock = match create(&lock_path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                OpenOptions::new().write(true).open(lock_path)?
            }
            Err(e) => return Err(e),
        };
        lock.try_lock()?;
        let unmarked = lock.metadata()?.len() == 0;
        let (snapshot, initialize) = match fs::read(&path) {
            Ok(bytes) => (serde_json::from_slice::<Snapshot>(&bytes)?, false),
            Err(e) if unmarked && e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => (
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
            lock,
            snapshot,
            poisoned: false,
        };
        if initialize {
            store.persist()?;
        }
        if unmarked {
            // A previous open may have stopped between rename and directory sync.
            store.sync_parent()?;
            store.lock.write_all(b"1")?;
            store.lock.sync_all()?;
            store.sync_parent()?;
        }
        Ok(store)
    }

    fn sync_parent(&self) -> io::Result<()> {
        File::open(self.path.parent().ok_or(io::ErrorKind::InvalidInput)?)?.sync_all()
    }

    pub fn accepted(&self) -> &[AcceptedReleaseRecord] {
        &self.snapshot.accepted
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
            self.sync_parent()
        };
        if let Err(error) = write() {
            let _ = fs::remove_file(temp);
            return Err(error);
        }
        self.poisoned = false;
        Ok(())
    }

    pub(super) fn resumable(&self, c: &Consumption) -> bool {
        !self.poisoned
            && self.snapshot.consumed.iter().any(|f| {
                f.receipt_id == c.receipt_id
                    && f.intent_id == c.intent_id
                    && f.request_id == c.request_id
                    && f.action_digest == c.action_digest
                    && f.approved_digest == c.approved_digest
                    && f.expires_at == c.expires_at
                    && f.expected_revision == c.expected_revision
                    && f.phase != Phase::Started
            })
    }

    /// Write the confirmed deadline before claiming the irreversible start.
    /// Reconciliation can repeat confirmation, but never a start.
    pub(super) fn claim_start(
        &mut self,
        c: &Consumption,
        now: impl Fn() -> i64,
    ) -> Result<(), DeployApprovalError> {
        use DeployApprovalError as Error;
        let index = self
            .snapshot
            .consumed
            .iter()
            .position(|f| f.receipt_id == c.receipt_id)
            .ok_or(Error::PersistenceFailed)?;
        if !self.resumable(c) {
            return Err(Error::ReceiptReplayed);
        }
        if self.snapshot.consumed[index].phase == Phase::Prepared {
            self.snapshot.consumed[index].phase = Phase::Confirmed {
                consume_until: c.expires_at,
            };
            self.persist().map_err(persistence_failure)?;
        }
        if now() / 1000 >= c.expires_at {
            return Err(Error::ReceiptExpired);
        }
        self.snapshot.consumed[index].phase = Phase::Started;
        self.persist().map_err(persistence_failure)?;
        if now() / 1000 >= c.expires_at {
            return Err(Error::ReceiptExpired);
        }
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
            approved_digest: c.approved_digest.clone(),
            expected_revision: c.expected_revision,
            phase: Phase::Prepared,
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

pub(super) fn persistence_failure(error: io::Error) -> DeployApprovalError {
    tracing::error!(%error, "deployment journal write failed");
    DeployApprovalError::PersistenceFailed
}
