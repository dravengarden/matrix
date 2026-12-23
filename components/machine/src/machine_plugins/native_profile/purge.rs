//! Descriptor-confined, mount-pinned, atomic-order Antigravity conversation
//! purge with durable per-operation journaling. Never follows symlinks at any
//! level from `auth_base`, never mutates account directories before passing
//! confinement checks, pins both device and Linux kernel mount ID across
//! traversal and recursive `brain/` deletion (including non-UTF-8 entries),
//! validates the entire SQLite unit before unlinking, and makes the main `.db`
//! durably absent before removing `.db-wal` / `.db-shm` on every attempt.

use super::*;
use crate::machine_plugins::remove_projection::{
    MountPin, open_named_provider_pinned, verify_entry_mount,
};
use std::io::{Read as _, Write as _};

const MAX_CONFINED_PURGE_DEPTH: usize = 32;
const PURGE_OPS_DIR: &str = "native-purge-ops";
/// Schema 1 looked for the conversation in `native/home` only. Its `Completed`
/// does not cover the homes of a portable login and is checked again.
const PURGE_OP_SCHEMA_NATIVE_HOME: u32 = 1;
const PURGE_OP_SCHEMA: u32 = 2;
/// Starts the detail of every `Purged` answer that covers all homes of the
/// account. The Controller (`native_conversation_gc`) settles nothing without it.
pub const PURGED_ALL_HOMES: &str = "absent from all homes";
const MAX_PURGE_OP_BYTES: usize = 4096;

/// Persisted lifecycle state for one Controller `operation_id` on this Machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativePurgeOpState {
    Started,
    Completed,
}

/// Result of executing a fenced native conversation purge on this Machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativePurgeDispatchResult {
    Observation(crate::provider_account::NativeConversationPurgeObservation),
    /// Outcome is unknown (e.g., operation already persisted `started` and
    /// writers are currently busy); caller MUST report `observation: None` so
    /// the Controller keeps the `'purging'` claim fenced and retries.
    Uncertain(String),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct NativePurgeOpJournal {
    schema: u32,
    operation_id: String,
    provider_id: String,
    account_id: String,
    native_conversation_id: String,
    state: NativePurgeOpState,
}

fn removed_detail(homes: usize) -> String {
    format!("{PURGED_ALL_HOMES}; removed from {homes} homes")
}

fn op_journal_filename(operation_id: &str) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(operation_id.as_bytes());
    let mut hex = String::with_capacity(64 + 5);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex.push_str(".json");
    hex
}

fn open_auth_base_pinned(
    auth_base: &Path,
    owner_uid: u32,
) -> Result<Option<(rustix::fd::OwnedFd, MountPin)>> {
    use rustix::fs::{FileType, Mode, OFlags, fstat, open};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = match open(auth_base, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => {
            return Err(anyhow::Error::new(error)).context("opening confined auth base");
        }
    };
    let meta = fstat(&fd).context("fstat confined auth base")?;
    ensure!(
        FileType::from_raw_mode(meta.st_mode) == FileType::Directory,
        "confined auth base is not a directory"
    );
    ensure!(
        meta.st_uid == owner_uid,
        "confined auth base is not owned by this user"
    );
    let pin = MountPin::of(&fd)?;
    Ok(Some((fd, pin)))
}

fn read_purge_op_journal(
    auth_base: &Path,
    purge: &crate::provider_account::NativeConversationPurgeRequest,
) -> Result<Option<NativePurgeOpState>> {
    use rustix::fs::{FileType, Mode, OFlags, fstat, openat};
    let owner_uid = rustix::process::geteuid().as_raw();
    let Some((base_fd, pin)) = open_auth_base_pinned(auth_base, owner_uid)? else {
        return Ok(None);
    };
    let Some(ops_fd) = open_owned_pinned_dir_opt(
        &base_fd,
        std::ffi::OsStr::new(PURGE_OPS_DIR),
        owner_uid,
        pin,
    )?
    else {
        return Ok(None);
    };
    let name = op_journal_filename(&purge.operation_id);
    // R3-F8: Open with `O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC` so a preexisting
    // FIFO cannot hang while holding `auth_candidates`, then validate the
    // actual opened file descriptor (file type, owner, mount pin, size bound).
    let file_fd = match openat(
        &ops_fd,
        name.as_str(),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => {
            return Err(anyhow::Error::new(error))
                .with_context(|| format!("opening native purge op journal {name}"));
        }
    };
    let meta = fstat(&file_fd).context("fstat native purge op journal")?;
    ensure!(
        FileType::from_raw_mode(meta.st_mode) == FileType::RegularFile,
        "native purge op journal is not a regular file"
    );
    ensure!(
        meta.st_uid == owner_uid,
        "native purge op journal is not owned by this user"
    );
    ensure!(
        meta.st_dev == pin.device(),
        "native purge op journal crosses filesystem boundary"
    );
    pin.verify(&file_fd)?;
    ensure!(
        meta.st_size >= 0
            && usize::try_from(meta.st_size).unwrap_or(usize::MAX) <= MAX_PURGE_OP_BYTES,
        "native purge op journal exceeds size bound"
    );
    let file = std::fs::File::from(file_fd);
    let mut bytes = Vec::new();
    file.take(u64::try_from(MAX_PURGE_OP_BYTES + 1).unwrap_or(u64::MAX))
        .read_to_end(&mut bytes)
        .context("reading native purge op journal")?;
    ensure!(
        bytes.len() <= MAX_PURGE_OP_BYTES,
        "native purge op journal exceeded size bound while reading"
    );
    let record: NativePurgeOpJournal =
        serde_json::from_slice(&bytes).context("parsing native purge op journal")?;
    ensure!(
        matches!(record.schema, PURGE_OP_SCHEMA_NATIVE_HOME | PURGE_OP_SCHEMA)
            && record.operation_id == purge.operation_id
            && record.provider_id == purge.provider_id
            && record.account_id == purge.account_id.as_str()
            && record.native_conversation_id == purge.native_conversation_id,
        "native purge op journal scope mismatch for operation {}",
        purge.operation_id
    );
    if record.schema == PURGE_OP_SCHEMA_NATIVE_HOME {
        return Ok(Some(NativePurgeOpState::Started));
    }
    Ok(Some(record.state))
}

fn write_purge_op_journal(
    auth_base: &Path,
    purge: &crate::provider_account::NativeConversationPurgeRequest,
    state: NativePurgeOpState,
) -> Result<()> {
    use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, openat, renameat, unlinkat};
    let owner_uid = rustix::process::geteuid().as_raw();
    let (base_fd, pin) = open_auth_base_pinned(auth_base, owner_uid)?
        .ok_or_else(|| anyhow::anyhow!("auth base missing while recording native purge journal"))?;
    // R3-F7: Sync `auth_base` on BOTH mkdir success and EEXIST so an
    // interrupted mkdir-then-fsync retry never writes `Started` or unlinks
    // before the journal directory entry itself is durable on disk.
    match mkdirat(&base_fd, PURGE_OPS_DIR, Mode::from_bits_truncate(0o700)) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => {
            rustix::fs::fsync(&base_fd).context("fsync auth base for purge ops dir")?;
        }
        Err(error) => {
            return Err(anyhow::Error::new(error)).context("creating native purge ops dir");
        }
    }
    let ops_fd = open_owned_pinned_dir_opt(
        &base_fd,
        std::ffi::OsStr::new(PURGE_OPS_DIR),
        owner_uid,
        pin,
    )?
    .ok_or_else(|| anyhow::anyhow!("native purge ops dir vanished"))?;
    let name = op_journal_filename(&purge.operation_id);
    // R3-F8: Create a fresh unique temp file with `O_CREAT | O_EXCL` (never
    // `O_TRUNC` on a preexisting name) so a preexisting hard link can never be
    // mutated or truncated outside the journal namespace.
    let tmp_name = format!(
        "{name}.tmp.{}.{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    );
    let payload = serde_json::to_vec(&NativePurgeOpJournal {
        schema: PURGE_OP_SCHEMA,
        operation_id: purge.operation_id.clone(),
        provider_id: purge.provider_id.clone(),
        account_id: purge.account_id.as_str().to_owned(),
        native_conversation_id: purge.native_conversation_id.clone(),
        state,
    })
    .context("serializing native purge op journal")?;
    let tmp_fd = openat(
        &ops_fd,
        tmp_name.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .context("creating native purge op journal temp file")?;
    let write_res: Result<()> = (|| {
        let mut file = std::fs::File::from(tmp_fd);
        file.write_all(&payload)
            .context("writing native purge op journal temp file")?;
        file.sync_all()
            .context("syncing native purge op journal temp file")?;
        drop(file);
        renameat(&ops_fd, tmp_name.as_str(), &ops_fd, name.as_str())
            .context("atomically installing native purge op journal")?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = unlinkat(&ops_fd, tmp_name.as_str(), AtFlags::empty());
        return Err(error);
    }
    rustix::fs::fsync(&ops_fd).context("fsync native purge ops dir")?;
    Ok(())
}

impl MachinePluginStore {
    /// Read-only lookup of a persisted per-operation native purge journal
    /// entry. Never creates or mutates any directory on disk.
    pub fn read_native_purge_op_state(
        &self,
        purge: &crate::provider_account::NativeConversationPurgeRequest,
    ) -> Result<Option<NativePurgeOpState>> {
        let _launch_guard = self.auth_candidates.lock();
        read_purge_op_journal(&self.auth_base, purge)
    }

    /// Descriptor-confined, mount-pinned, error-propagating removal of one
    /// Antigravity conversation's local artifacts (`conversations/<uuid>.db{,-wal,-shm}`
    /// as one verified unit, `brain/<uuid>`, and `annotations/<uuid>.pbtxt`) in
    /// every home of this account ([`conversation_homes`]).
    pub fn purge_antigravity_conversation_confined(&self, native_session_id: &str) -> Result<()> {
        let _ = self.purge_antigravity_conversation_confined_with_hook(
            native_session_id,
            false,
            &|| Ok(()),
            &|| Ok(()),
        )?;
        Ok(())
    }

    fn purge_antigravity_conversation_confined_with_hook(
        &self,
        native_session_id: &str,
        recovering_started: bool,
        before_first_unlink: &dyn Fn() -> Result<()>,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<usize> {
        ensure!(
            !self.account_id.is_default(),
            "named account required for native conversation purge"
        );
        let parsed = uuid::Uuid::parse_str(native_session_id)
            .context("native conversation ID must be a canonical UUID")?;
        ensure!(
            parsed.hyphenated().to_string() == native_session_id,
            "native conversation ID must be canonical lowercase hyphenated UUID"
        );
        purge_antigravity_conversation_from_base(
            &self.auth_base,
            self.account_id.as_str(),
            native_session_id,
            recovering_started,
            before_first_unlink,
            checkpoint,
        )
    }

    fn check_native_purge_quiescence_locked(
        &self,
        purge: &crate::provider_account::NativeConversationPurgeRequest,
        scoped: &Self,
    ) -> Result<Option<String>> {
        if let Some(receipt) = self.account_worker_exit_current(&purge.source_session_id)?
            && !receipt.tree_exited
        {
            return Ok(Some(
                "source session worker exit receipt is not confirmed exited".into(),
            ));
        }
        let scan = self.account_worker_exits_scan_locked(&purge.account_id, &purge.provider_id)?;
        if !scan.errors.is_empty() {
            return Ok(Some(format!(
                "account worker exit journals unreadable: {}",
                scan.errors.join("; ")
            )));
        }
        for exit in scan.exits {
            if !exit.tree_exited {
                return Ok(Some(format!(
                    "account worker session {} exit is unconfirmed",
                    exit.session
                )));
            }
        }
        if let Err(error) = scoped.ensure_native_auth_trees_exited_locked(&purge.provider_id) {
            return Ok(Some(format!(
                "native auth tree exit unconfirmed: {error:#}"
            )));
        }
        if let Err(error) = self.ensure_direct_usage_unit_absent_locked(&purge.account_id) {
            return Ok(Some(format!(
                "direct native usage unit unconfirmed: {error:#}"
            )));
        }
        Ok(None)
    }

    /// Hold the `auth_candidates` launch serialization lock while verifying
    /// the caller holds the account purge guard and current monotonic attempt
    /// fence, reconciling any durable per-operation purge journal, scanning
    /// EVERY durable worker exit journal (plus auth & direct usage units) for
    /// `(account_id, provider_id)`, and removing the conversation artifacts
    /// through confined traversal without creating or chmod'ing directories
    /// beforehand.
    #[cfg(test)]
    pub fn purge_native_conversation_fenced(
        &self,
        purge: &crate::provider_account::NativeConversationPurgeRequest,
    ) -> Result<NativePurgeDispatchResult> {
        self.purge_native_conversation_until(
            purge,
            std::time::Instant::now() + std::time::Duration::from_secs(60),
            &std::sync::atomic::AtomicBool::new(false),
        )
    }

    pub fn purge_native_conversation_until(
        &self,
        purge: &crate::provider_account::NativeConversationPurgeRequest,
        deadline: std::time::Instant,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<NativePurgeDispatchResult> {
        let checkpoint = || {
            ensure!(
                std::time::Instant::now() < deadline
                    && !cancelled.load(std::sync::atomic::Ordering::Acquire),
                "native purge attempt timed out or cancelled"
            );
            ensure!(
                self.is_current_native_purge_attempt(&purge.operation_id, purge.attempt),
                "native purge attempt superseded"
            );
            Ok(())
        };
        let result = self.purge_native_conversation_checked(purge, &checkpoint);
        if let Err(error) = checkpoint() {
            return Ok(NativePurgeDispatchResult::Uncertain(format!(
                "{error:#}; retry required"
            )));
        }
        result
    }

    fn purge_native_conversation_checked(
        &self,
        purge: &crate::provider_account::NativeConversationPurgeRequest,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<NativePurgeDispatchResult> {
        use crate::provider_account::{
            NativeConversationPurgeObservation, NativeConversationPurgeOutcome,
        };
        let Some(_launch_guard) = self.auth_candidates.try_lock() else {
            return Ok(NativePurgeDispatchResult::Uncertain(
                "launch serialization busy during purge revalidation".into(),
            ));
        };
        checkpoint()?;
        self.ensure_native_purge_active(&purge.account_id)?;
        if !self.is_current_native_purge_attempt(&purge.operation_id, purge.attempt) {
            return Ok(NativePurgeDispatchResult::Uncertain(format!(
                "purge attempt {} is invalid or superseded for {}",
                purge.attempt, purge.operation_id
            )));
        }
        let prior_state = read_purge_op_journal(&self.auth_base, purge)?;
        if prior_state == Some(NativePurgeOpState::Completed) {
            return Ok(NativePurgeDispatchResult::Observation(
                NativeConversationPurgeObservation {
                    request: purge.clone(),
                    outcome: NativeConversationPurgeOutcome::Purged,
                    detail: Some(PURGED_ALL_HOMES.into()),
                },
            ));
        }
        let already_started = prior_state == Some(NativePurgeOpState::Started);
        let defer_or_uncertain = |detail: String| -> Result<NativePurgeDispatchResult> {
            if already_started
                || !self.can_publish_native_purge_busy(&purge.operation_id, purge.attempt)
            {
                Ok(NativePurgeDispatchResult::Uncertain(format!(
                    "purge operation cannot safely release claim; {detail}"
                )))
            } else {
                Ok(NativePurgeDispatchResult::Observation(
                    NativeConversationPurgeObservation {
                        request: purge.clone(),
                        outcome: NativeConversationPurgeOutcome::Busy,
                        detail: Some(detail),
                    },
                ))
            }
        };
        let scoped = self.for_account_readonly(&purge.account_id);
        if let Some(reason) = self.check_native_purge_quiescence_locked(purge, &scoped)? {
            return defer_or_uncertain(reason);
        }
        checkpoint()?;
        if already_started
            && !self.try_commit_native_purge_started(&purge.operation_id, purge.attempt)
        {
            return Ok(NativePurgeDispatchResult::Uncertain(format!(
                "purge attempt {} superseded before recovering unlink",
                purge.attempt
            )));
        }
        let superseded = std::cell::Cell::new(false);
        let removed_homes = match scoped.purge_antigravity_conversation_confined_with_hook(
            &purge.native_conversation_id,
            already_started,
            &|| {
                checkpoint()?;
                if !self.is_current_native_purge_attempt(&purge.operation_id, purge.attempt) {
                    superseded.set(true);
                    anyhow::bail!(
                        "purge attempt {} superseded before Started journal",
                        purge.attempt
                    );
                }
                write_purge_op_journal(&self.auth_base, purge, NativePurgeOpState::Started)?;
                // R4-F4: Atomically transition queued -> started after the
                // Started journal is synced; if a newer attempt superseded us
                // during journal I/O, abort before unlinking so the newer
                // attempt recovers from Started cleanly.
                if !self.try_commit_native_purge_started(&purge.operation_id, purge.attempt) {
                    superseded.set(true);
                    anyhow::bail!(
                        "purge attempt {} superseded during Started journal sync",
                        purge.attempt
                    );
                }
                checkpoint()
            },
            checkpoint,
        ) {
            Ok(removed) => removed,
            Err(error) if superseded.get() => {
                return Ok(NativePurgeDispatchResult::Uncertain(format!("{error:#}")));
            }
            Err(error) => return Err(error),
        };
        checkpoint()?;
        if removed_homes > 0 || already_started {
            write_purge_op_journal(&self.auth_base, purge, NativePurgeOpState::Completed)?;
        }
        Ok(NativePurgeDispatchResult::Observation(
            NativeConversationPurgeObservation {
                request: purge.clone(),
                outcome: NativeConversationPurgeOutcome::Purged,
                detail: Some(removed_detail(removed_homes)),
            },
        ))
    }
}

fn open_owned_pinned_dir_opt(
    parent: &rustix::fd::OwnedFd,
    segment: &std::ffi::OsStr,
    owner_uid: u32,
    pin: MountPin,
) -> Result<Option<rustix::fd::OwnedFd>> {
    use rustix::fs::{FileType, Mode, OFlags, fstat, openat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = match openat(parent, segment, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => {
            return Err(anyhow::Error::new(error)).with_context(|| {
                format!(
                    "opening confined directory {}",
                    Path::new(segment).display()
                )
            });
        }
    };
    let meta = fstat(&fd)
        .with_context(|| format!("fstat confined directory {}", Path::new(segment).display()))?;
    ensure!(
        FileType::from_raw_mode(meta.st_mode) == FileType::Directory,
        "confined path {} is not a directory",
        Path::new(segment).display()
    );
    ensure!(
        meta.st_uid == owner_uid,
        "confined directory {} is not owned by this user",
        Path::new(segment).display()
    );
    pin.verify(&fd)?;
    Ok(Some(fd))
}

fn validate_owned_pinned_regular_file(
    dir: &rustix::fd::OwnedFd,
    name: &str,
    owner_uid: u32,
    pin: MountPin,
) -> Result<bool> {
    use rustix::fs::{AtFlags, FileType, statat};
    let meta = match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(meta) => meta,
        Err(rustix::io::Errno::NOENT) => return Ok(false),
        Err(error) => {
            return Err(anyhow::Error::new(error))
                .with_context(|| format!("statat confined file {name:?}"));
        }
    };
    ensure!(
        FileType::from_raw_mode(meta.st_mode) == FileType::RegularFile,
        "refusing to unlink non-regular file {name:?}"
    );
    ensure!(
        meta.st_uid == owner_uid,
        "refusing to unlink file {name:?} owned by another user"
    );
    ensure!(
        meta.st_dev == pin.device(),
        "refusing to unlink file {name:?} on another filesystem"
    );
    verify_entry_mount(dir, name, pin)?;
    Ok(true)
}

fn unlink_regular_ignore_enoent(dir: &rustix::fd::OwnedFd, name: &str) -> Result<()> {
    use rustix::fs::{AtFlags, unlinkat};
    match unlinkat(dir, name, AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(error) => Err(anyhow::Error::new(error))
            .with_context(|| format!("unlinkat confined file {name:?}")),
    }
}

fn ensure_entry_absent(dir: &rustix::fd::OwnedFd, name: &str) -> Result<()> {
    use rustix::fs::{AtFlags, statat};
    match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(rustix::io::Errno::NOENT) => Ok(()),
        Ok(_) => anyhow::bail!("confined entry {name:?} still exists after removal"),
        Err(error) => {
            Err(anyhow::Error::new(error)).with_context(|| format!("verifying removal of {name:?}"))
        }
    }
}

fn read_confined_entries(
    dir_fd: &rustix::fd::OwnedFd,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Vec<std::ffi::CString>> {
    use rustix::fs::{Dir, Mode, OFlags, openat};
    // Open a fresh descriptor on `.` so `Dir::read_from` starts at offset 0
    // even if a caller validated the same directory descriptor beforehand.
    let dup = openat(
        dir_fd,
        ".",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .context("reopening confined directory for listing")?;
    let mut entries = Vec::new();
    let dir_reader = Dir::read_from(&dup).context("reading confined directory")?;
    for entry in dir_reader {
        checkpoint()?;
        let entry = entry.context("iterating confined directory")?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        entries.push(std::ffi::CString::new(name).context("invalid confined entry name")?);
    }
    Ok(entries)
}

fn validate_confined_dir_tree(
    dir_fd: &rustix::fd::OwnedFd,
    owner_uid: u32,
    pin: MountPin,
    depth: usize,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<()> {
    use rustix::fs::{AtFlags, FileType, statat};
    checkpoint()?;
    ensure!(
        depth <= MAX_CONFINED_PURGE_DEPTH,
        "confined directory tree exceeded maximum depth"
    );
    pin.verify(dir_fd)?;
    for name in read_confined_entries(dir_fd, checkpoint)? {
        checkpoint()?;
        let meta = match statat(dir_fd, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(meta) => meta,
            Err(rustix::io::Errno::NOENT) => continue,
            Err(error) => {
                return Err(anyhow::Error::new(error))
                    .with_context(|| format!("statat confined entry {name:?}"));
            }
        };
        ensure!(
            meta.st_uid == owner_uid,
            "refusing to remove entry {name:?} owned by another user"
        );
        ensure!(
            meta.st_dev == pin.device(),
            "refusing to traverse entry {name:?} across filesystem boundary"
        );
        let kind = FileType::from_raw_mode(meta.st_mode);
        if kind == FileType::Directory {
            let os_name = std::os::unix::ffi::OsStrExt::from_bytes(name.as_bytes());
            if let Some(child_fd) = open_owned_pinned_dir_opt(dir_fd, os_name, owner_uid, pin)? {
                validate_confined_dir_tree(&child_fd, owner_uid, pin, depth + 1, checkpoint)?;
            }
        } else {
            // Verify mount identity via byte-preserving `O_PATH | O_NOFOLLOW`
            // on EVERY non-directory entry (regular files, symlinks, non-UTF-8
            // names, etc.) so single-entry bind mounts can never slip past.
            verify_entry_mount(dir_fd, name.as_c_str(), pin)?;
        }
    }
    Ok(())
}

fn remove_confined_dir_tree(
    dir_fd: &rustix::fd::OwnedFd,
    owner_uid: u32,
    pin: MountPin,
    depth: usize,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<()> {
    use rustix::fs::{AtFlags, FileType, Mode, fchmod, fstat, statat, unlinkat};
    checkpoint()?;
    ensure!(
        depth <= MAX_CONFINED_PURGE_DEPTH,
        "confined directory tree exceeded maximum depth"
    );
    pin.verify(dir_fd)?;
    let dir_meta = fstat(dir_fd).context("fstat confined directory before removal")?;
    ensure!(
        dir_meta.st_uid == owner_uid,
        "confined directory is not owned by this user"
    );
    let mode = Mode::from_raw_mode(dir_meta.st_mode);
    if !mode.contains(Mode::RWXU) {
        fchmod(dir_fd, mode | Mode::RWXU).context("restoring owner permissions on confined dir")?;
    }
    for name in read_confined_entries(dir_fd, checkpoint)? {
        checkpoint()?;
        let meta = match statat(dir_fd, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(meta) => meta,
            Err(rustix::io::Errno::NOENT) => continue,
            Err(error) => {
                return Err(anyhow::Error::new(error))
                    .with_context(|| format!("statat confined entry {name:?}"));
            }
        };
        ensure!(
            meta.st_uid == owner_uid,
            "refusing to remove entry {name:?} owned by another user"
        );
        ensure!(
            meta.st_dev == pin.device(),
            "refusing to remove entry {name:?} across filesystem boundary"
        );
        let kind = FileType::from_raw_mode(meta.st_mode);
        if kind == FileType::Directory {
            let os_name = std::os::unix::ffi::OsStrExt::from_bytes(name.as_bytes());
            if let Some(child_fd) = open_owned_pinned_dir_opt(dir_fd, os_name, owner_uid, pin)? {
                remove_confined_dir_tree(&child_fd, owner_uid, pin, depth + 1, checkpoint)?;
            }
            checkpoint()?;
            match unlinkat(dir_fd, name.as_c_str(), AtFlags::REMOVEDIR) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                Err(error) => {
                    return Err(anyhow::Error::new(error))
                        .with_context(|| format!("rmdir confined subdir {name:?}"));
                }
            }
        } else {
            verify_entry_mount(dir_fd, name.as_c_str(), pin)?;
            // Unlink regular files, symlinks, etc. directly without traversing.
            checkpoint()?;
            match unlinkat(dir_fd, name.as_c_str(), AtFlags::empty()) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                Err(error) => {
                    return Err(anyhow::Error::new(error))
                        .with_context(|| format!("unlink confined entry {name:?}"));
                }
            }
        }
    }
    rustix::fs::fsync(dir_fd).context("fsync confined directory")?;
    Ok(())
}

struct SqliteUnitPresence {
    db: bool,
    wal: bool,
    shm: bool,
}

impl SqliteUnitPresence {
    fn any(&self) -> bool {
        self.db || self.wal || self.shm
    }
}

fn validate_sqlite_unit(
    conv_fd: &rustix::fd::OwnedFd,
    native_session_id: &str,
    owner_uid: u32,
    pin: MountPin,
) -> Result<SqliteUnitPresence> {
    let db = format!("{native_session_id}.db");
    let wal = format!("{native_session_id}.db-wal");
    let shm = format!("{native_session_id}.db-shm");
    Ok(SqliteUnitPresence {
        db: validate_owned_pinned_regular_file(conv_fd, &db, owner_uid, pin)?,
        wal: validate_owned_pinned_regular_file(conv_fd, &wal, owner_uid, pin)?,
        shm: validate_owned_pinned_regular_file(conv_fd, &shm, owner_uid, pin)?,
    })
}

fn purge_sqlite_unit_atomic(
    conv_fd: &rustix::fd::OwnedFd,
    native_session_id: &str,
    owner_uid: u32,
    pin: MountPin,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let db = format!("{native_session_id}.db");
    let wal = format!("{native_session_id}.db-wal");
    let shm = format!("{native_session_id}.db-shm");
    let present = validate_sqlite_unit(conv_fd, native_session_id, owner_uid, pin)?;
    if !present.any() {
        return Ok(());
    }
    // Always unlink `.db` (if present), verify it is absent, and sync
    // `conversations/` on EVERY attempt — including retries after an
    // interruption between unlinking `.db` and syncing the directory — BEFORE
    // touching `.db-wal` or `.db-shm`.
    checkpoint()?;
    if present.db {
        unlink_regular_ignore_enoent(conv_fd, &db)?;
    }
    ensure_entry_absent(conv_fd, &db)?;
    rustix::fs::fsync(conv_fd).context("fsync conversations dir before removing WAL/SHM")?;
    checkpoint()?;
    if present.wal {
        unlink_regular_ignore_enoent(conv_fd, &wal)?;
    }
    checkpoint()?;
    if present.shm {
        unlink_regular_ignore_enoent(conv_fd, &shm)?;
    }
    for file in [&db, &wal, &shm] {
        ensure_entry_absent(conv_fd, file)?;
    }
    rustix::fs::fsync(conv_fd).context("fsync conversations dir after unit removal")?;
    Ok(())
}

/// One conversation's artifacts in one Antigravity home, validated read-only.
struct HomeArtifacts {
    conversations: Option<rustix::fd::OwnedFd>,
    has_sqlite: bool,
    annotations: Option<rustix::fd::OwnedFd>,
    has_annotation: bool,
    brain: Option<rustix::fd::OwnedFd>,
    brain_target: Option<rustix::fd::OwnedFd>,
}

impl HomeArtifacts {
    fn any(&self) -> bool {
        self.has_sqlite || self.has_annotation || self.brain_target.is_some()
    }
}

/// Every home of the account that can hold a conversation, as path segments
/// below the provider directory. A native login keeps one home in `native`.
/// A portable login has one home for each credential generation, and a
/// conversation stays in the home it started in, so all of them are read.
fn conversation_homes(
    provider_fd: &rustix::fd::OwnedFd,
    owner_uid: u32,
    pin: MountPin,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Vec<Vec<std::ffi::OsString>>> {
    let mut homes = vec![vec!["native".into(), "home".into()]];
    let mut cursor = None;
    for segment in ["runtime", "generations"] {
        let parent = cursor.as_ref().unwrap_or(provider_fd);
        let Some(next) = open_owned_pinned_dir_opt(parent, segment.as_ref(), owner_uid, pin)?
        else {
            return Ok(homes);
        };
        cursor = Some(next);
    }
    let Some(generations) = cursor else {
        return Ok(homes);
    };
    let mut numbers = Vec::new();
    for name in read_confined_entries(&generations, checkpoint)? {
        // A tombstone of generation retention is already being removed.
        if let Some(number) = name
            .to_str()
            .ok()
            .and_then(crate::machine_plugins::retirement::auth::numeric_generation)
        {
            numbers.push(number);
        }
    }
    numbers.sort_unstable();
    homes.extend(numbers.into_iter().map(|number| {
        vec![
            "runtime".into(),
            "generations".into(),
            number.to_string().into(),
            "home".into(),
        ]
    }));
    Ok(homes)
}

fn inspect_home(
    provider_fd: &rustix::fd::OwnedFd,
    home: &[std::ffi::OsString],
    native_session_id: &str,
    owner_uid: u32,
    pin: MountPin,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Option<HomeArtifacts>> {
    checkpoint()?;
    let mut cursor = None;
    for segment in home
        .iter()
        .map(std::ffi::OsString::as_os_str)
        .chain([".gemini".as_ref(), "antigravity-cli".as_ref()])
    {
        let parent = cursor.as_ref().unwrap_or(provider_fd);
        let Some(next) = open_owned_pinned_dir_opt(parent, segment, owner_uid, pin)? else {
            return Ok(None);
        };
        cursor = Some(next);
    }
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    let open = |name: &str| open_owned_pinned_dir_opt(&cursor, name.as_ref(), owner_uid, pin);

    let conversations = open("conversations")?;
    let has_sqlite = match conversations.as_ref() {
        Some(fd) => validate_sqlite_unit(fd, native_session_id, owner_uid, pin)?.any(),
        None => false,
    };
    let annotations = open("annotations")?;
    let has_annotation = match annotations.as_ref() {
        Some(fd) => validate_owned_pinned_regular_file(
            fd,
            &format!("{native_session_id}.pbtxt"),
            owner_uid,
            pin,
        )?,
        None => false,
    };
    let brain = open("brain")?;
    let brain_target = match brain.as_ref() {
        Some(fd) => open_owned_pinned_dir_opt(fd, native_session_id.as_ref(), owner_uid, pin)?,
        None => None,
    };
    if let Some(target) = brain_target.as_ref() {
        validate_confined_dir_tree(target, owner_uid, pin, 0, checkpoint)?;
    }
    Ok(Some(HomeArtifacts {
        conversations,
        has_sqlite,
        annotations,
        has_annotation,
        brain,
        brain_target,
    }))
}

/// Atomic-order confined removal + directory fsyncs of one validated home.
/// R3-F6: On recovery from an interrupted `Started` purge, verify absence and
/// sync EVERY existing relevant parent directory (even when its entries were
/// already unlinked before the interruption) so no entry can reappear on power
/// loss after recording `Completed`.
fn remove_home_artifacts(
    home: &HomeArtifacts,
    native_session_id: &str,
    owner_uid: u32,
    pin: MountPin,
    recovering_started: bool,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<()> {
    use rustix::fs::{AtFlags, unlinkat};
    checkpoint()?;
    if let Some(conv_fd) = home.conversations.as_ref() {
        if home.has_sqlite {
            purge_sqlite_unit_atomic(conv_fd, native_session_id, owner_uid, pin, checkpoint)?;
        } else if recovering_started {
            for suffix in [".db", ".db-wal", ".db-shm"] {
                ensure_entry_absent(conv_fd, &format!("{native_session_id}{suffix}"))?;
            }
            rustix::fs::fsync(conv_fd)
                .context("fsync conversations dir on native purge recovery")?;
        }
    }

    checkpoint()?;
    if let Some(ann_fd) = home.annotations.as_ref() {
        let ann = format!("{native_session_id}.pbtxt");
        if home.has_annotation {
            unlink_regular_ignore_enoent(ann_fd, &ann)?;
            ensure_entry_absent(ann_fd, &ann)?;
            rustix::fs::fsync(ann_fd).context("fsync annotations dir")?;
        } else if recovering_started {
            ensure_entry_absent(ann_fd, &ann)?;
            rustix::fs::fsync(ann_fd).context("fsync annotations dir on native purge recovery")?;
        }
    }

    checkpoint()?;
    if let Some(brain_fd) = home.brain.as_ref() {
        if let Some(target_fd) = home.brain_target.as_ref() {
            remove_confined_dir_tree(target_fd, owner_uid, pin, 0, checkpoint)?;
            checkpoint()?;
            match unlinkat(brain_fd, native_session_id, AtFlags::REMOVEDIR) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                Err(error) => {
                    return Err(anyhow::Error::new(error))
                        .with_context(|| format!("removing brain directory {native_session_id}"));
                }
            }
            ensure_entry_absent(brain_fd, native_session_id)?;
            rustix::fs::fsync(brain_fd).context("fsync brain dir")?;
        } else if recovering_started {
            ensure_entry_absent(brain_fd, native_session_id)?;
            rustix::fs::fsync(brain_fd).context("fsync brain dir on native purge recovery")?;
        }
    }
    Ok(())
}

/// Returns the number of homes the conversation was removed from.
fn purge_antigravity_conversation_from_base(
    auth_base: &Path,
    account: &str,
    native_session_id: &str,
    recovering_started: bool,
    before_first_unlink: &dyn Fn() -> Result<()>,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<usize> {
    checkpoint()?;
    let owner_uid = rustix::process::geteuid().as_raw();
    let Some((provider_fd, pin)) =
        open_named_provider_pinned(auth_base, account, "antigravity", owner_uid)?
    else {
        return Ok(0);
    };
    let inspect = |home: &[std::ffi::OsString]| {
        inspect_home(
            &provider_fd,
            home,
            native_session_id,
            owner_uid,
            pin,
            checkpoint,
        )
    };

    // Phase 1: Complete read-only confinement validation of every home BEFORE
    // persisting `"started"` or touching any file on disk. Only homes that
    // hold the conversation keep their descriptors: an account can have
    // hundreds of generations.
    let homes = conversation_homes(&provider_fd, owner_uid, pin, checkpoint)?;
    let mut found = Vec::new();
    for home in &homes {
        if let Some(artifacts) = inspect(home)?.filter(HomeArtifacts::any) {
            found.push(artifacts);
        }
    }

    // Phase 2: Persist durable `"started"` operation marker BEFORE the first unlink.
    if !found.is_empty() {
        before_first_unlink()?;
    }

    // Phase 3: Remove, then on recovery verify and sync every home.
    for artifacts in &found {
        remove_home_artifacts(
            artifacts,
            native_session_id,
            owner_uid,
            pin,
            recovering_started,
            checkpoint,
        )?;
    }
    if recovering_started {
        for home in &homes {
            if let Some(artifacts) = inspect(home)? {
                remove_home_artifacts(
                    &artifacts,
                    native_session_id,
                    owner_uid,
                    pin,
                    true,
                    checkpoint,
                )?;
            }
        }
    }
    Ok(found.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_account::{
        NativeConversationPurgeObservation, NativeConversationPurgeOutcome,
        NativeConversationPurgeRequest, ProviderAccountId,
    };
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn intermediate_symlink_cannot_redirect_purge_into_other_account() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let victim: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let attacker: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();

        let victim_scoped = store.for_account(&victim).unwrap();
        let victim_base = victim_scoped
            .native_profile_root("antigravity")
            .join("home/.gemini/antigravity-cli");
        fs::create_dir_all(victim_base.join("conversations")).unwrap();
        let victim_db = victim_base
            .join("conversations")
            .join(format!("{conv_id}.db"));
        fs::write(&victim_db, b"victim-db").unwrap();

        // Point attacker's `providers/antigravity` to victim's `providers/antigravity`.
        let attacker_providers = store
            .auth_base
            .join("accounts")
            .join(attacker.as_str())
            .join("providers");
        fs::create_dir_all(&attacker_providers).unwrap();
        let victim_provider = store
            .auth_base
            .join("accounts")
            .join(victim.as_str())
            .join("providers/antigravity");
        std::os::unix::fs::symlink(&victim_provider, attacker_providers.join("antigravity"))
            .unwrap();

        let attacker_scoped = store.for_account_readonly(&attacker);
        let err = attacker_scoped
            .purge_antigravity_conversation_confined(&conv_id)
            .unwrap_err();
        assert!(!err.to_string().is_empty(), "expected symlink refusal");
        assert!(
            victim_db.exists(),
            "victim account conversation must remain untouched"
        );
    }

    #[test]
    fn refused_shm_symlink_preserves_db_and_wal() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();
        let conv_dir = scoped
            .native_profile_root("antigravity")
            .join("home/.gemini/antigravity-cli/conversations");
        fs::create_dir_all(&conv_dir).unwrap();
        let db = conv_dir.join(format!("{conv_id}.db"));
        let wal = conv_dir.join(format!("{conv_id}.db-wal"));
        let shm = conv_dir.join(format!("{conv_id}.db-shm"));
        fs::write(&db, b"sqlite-main").unwrap();
        fs::write(&wal, b"sqlite-wal").unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("outside.shm");
        fs::write(&target, b"keep").unwrap();
        std::os::unix::fs::symlink(&target, &shm).unwrap();

        assert!(
            scoped
                .purge_antigravity_conversation_confined(&conv_id)
                .is_err()
        );
        assert!(
            db.exists(),
            "main db must not be unlinked before full unit validation"
        );
        assert!(
            wal.exists(),
            "WAL must not be unlinked before full unit validation"
        );
        assert!(target.exists(), "symlink target must remain intact");
    }

    #[test]
    fn mount_pin_mismatch_refuses_recursive_brain_deletion_including_non_utf8_entries() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("brain_target");
        fs::create_dir_all(tree.join("nested")).unwrap();
        let keep_file = tree.join("nested/keep.txt");
        fs::write(&keep_file, b"keep").unwrap();
        let non_utf8 = tree.join(std::ffi::OsStr::from_bytes(b"entry-\xff-raw.bin"));
        fs::write(&non_utf8, b"raw-bytes").unwrap();

        let fd = rustix::fs::open(
            &tree,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .unwrap();
        let owner_uid = rustix::process::geteuid().as_raw();
        let good_pin = MountPin::of(&fd).unwrap();
        let wrong_pin = good_pin.with_mismatched_mount_for_test();

        assert!(validate_confined_dir_tree(&fd, owner_uid, wrong_pin, 0, &|| Ok(())).is_err());
        assert!(remove_confined_dir_tree(&fd, owner_uid, wrong_pin, 0, &|| Ok(())).is_err());
        assert!(
            keep_file.exists() && non_utf8.exists(),
            "files (including non-UTF-8 entries) under mismatched mount must never be unlinked"
        );

        // Under the real mount pin, both UTF-8 and non-UTF-8 entries validate and remove cleanly.
        validate_confined_dir_tree(&fd, owner_uid, good_pin, 0, &|| Ok(())).unwrap();
        remove_confined_dir_tree(&fd, owner_uid, good_pin, 0, &|| Ok(())).unwrap();
        assert!(!keep_file.exists() && !non_utf8.exists());
    }

    #[test]
    fn expired_purge_attempt_reports_uncertain_and_releases_guard() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(dir.path());
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let request = NativeConversationPurgeRequest {
            operation_id: "op-expired".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            source_session_id: "sess-deleted".into(),
            native_conversation_id: uuid::Uuid::new_v4().to_string(),
            attempt: 1,
        };
        {
            let _guard = store.acquire_native_purge_guard(&account);
            let result = store
                .purge_native_conversation_until(
                    &request,
                    std::time::Instant::now(),
                    &std::sync::atomic::AtomicBool::new(false),
                )
                .unwrap();
            assert!(
                matches!(result, NativePurgeDispatchResult::Uncertain(detail) if detail.contains("timed out"))
            );
        }
        assert!(store.ensure_no_native_purge_active(&account).is_ok());
        assert_eq!(store.read_native_purge_op_state(&request).unwrap(), None);
    }

    #[test]
    fn fenced_purge_uses_readonly_scope_without_mutating_unvalidated_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();
        let accounts_dir = store.auth_base.join("accounts");
        fs::create_dir_all(&accounts_dir).unwrap();
        let acct_dir = accounts_dir.join(account.as_str());
        fs::create_dir_all(&acct_dir).unwrap();
        // Give the account dir a distinct non-0700 mode; a readonly purge must
        // NOT chmod it before or during confinement validation.
        fs::set_permissions(&acct_dir, fs::Permissions::from_mode(0o755)).unwrap();

        let req = NativeConversationPurgeRequest {
            operation_id: "op-readonly".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            source_session_id: "sess-deleted".into(),
            native_conversation_id: conv_id,
            attempt: 1,
        };
        let _guard = store.acquire_native_purge_guard(&account);
        let res = store.purge_native_conversation_fenced(&req).unwrap();
        assert!(matches!(
            res,
            NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
                outcome: NativeConversationPurgeOutcome::Purged,
                ..
            })
        ));
        let mode = fs::symlink_metadata(&acct_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o755,
            "fenced purge must not chmod account directory before/outside confined traversal"
        );
        assert!(
            !acct_dir.join("providers").exists(),
            "fenced purge must not create absent account subdirectories"
        );
    }

    fn write_artifacts<'a>(paths: impl IntoIterator<Item = &'a PathBuf>, contents: &[u8]) {
        for path in paths {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }

    #[test]
    fn fenced_purge_reconciles_started_and_completed_operations_by_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();
        let scoped = store.for_account(&account).unwrap();
        let agy_root = scoped
            .native_profile_root("antigravity")
            .join("home/.gemini/antigravity-cli");
        let conv_dir = agy_root.join("conversations");
        fs::create_dir_all(&conv_dir).unwrap();
        let db = conv_dir.join(format!("{conv_id}.db"));
        let wal = conv_dir.join(format!("{conv_id}.db-wal"));
        fs::write(&db, b"db").unwrap();
        fs::write(&wal, b"wal").unwrap();
        let old_annotation = agy_root.join(format!("annotations/{conv_id}.pbtxt"));
        let old_brain = agy_root.join(format!("brain/{conv_id}/data"));
        write_artifacts([&old_annotation, &old_brain], b"retired conversation");

        let replacement = uuid::Uuid::new_v4();
        let replacement_files = [
            conv_dir.join(format!("{replacement}.db")),
            conv_dir.join(format!("{replacement}.db-wal")),
            conv_dir.join(format!("{replacement}.db-shm")),
            agy_root.join(format!("annotations/{replacement}.pbtxt")),
            agy_root.join(format!("brain/{replacement}/data")),
        ];
        write_artifacts(&replacement_files, b"replacement conversation");

        let req = NativeConversationPurgeRequest {
            operation_id: "op-reconcile-1".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            source_session_id: "sess-renewed".into(),
            native_conversation_id: conv_id.clone(),
            attempt: 1,
        };

        // Calling fenced purge without holding NativePurgeGuard fails closed.
        assert!(store.purge_native_conversation_fenced(&req).is_err());
        assert!(db.exists());

        let guard = store.acquire_native_purge_guard(&account);
        assert!(store.ensure_no_native_purge_active(&account).is_err());
        assert!(
            store
                .ensure_named_account_not_fenced(&account, "antigravity")
                .is_err()
        );

        // Before `"started"` is persisted, an unconfirmed second worker returns Busy.
        let other_launch = store.begin_account_worker("sess-other", &account).unwrap();
        let obs = store.purge_native_conversation_fenced(&req).unwrap();
        assert!(matches!(
            obs,
            NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
                outcome: NativeConversationPurgeOutcome::Busy,
                ..
            })
        ));
        assert!(db.exists());

        // Simulate an interrupted attempt that persisted `"started"` and unlinked
        // `.db` while leaving `.db-wal`, followed by another active worker.
        write_purge_op_journal(&store.auth_base, &req, NativePurgeOpState::Started).unwrap();
        fs::remove_file(&db).unwrap();
        let uncertain = store.purge_native_conversation_fenced(&req).unwrap();
        assert!(
            matches!(uncertain, NativePurgeDispatchResult::Uncertain(_)),
            "once started is durable, busy writers must yield Uncertain (never Busy): {uncertain:?}"
        );
        assert!(
            wal.exists(),
            "must not touch remaining WAL while worker is unconfirmed"
        );

        // Once the other worker confirms exit, retry finishes WAL removal (with
        // unconditional directory fsync after proving .db absent) and records Completed.
        store
            .record_account_worker_exit_current("sess-other", &account, other_launch)
            .unwrap();
        let done = store.purge_native_conversation_fenced(&req).unwrap();
        assert!(matches!(
            done,
            NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
                outcome: NativeConversationPurgeOutcome::Purged,
                ..
            })
        ));
        assert!(!wal.exists());
        assert!(!old_annotation.exists());
        assert!(!old_brain.parent().unwrap().exists());
        for path in replacement_files {
            assert_eq!(fs::read(path).unwrap(), b"replacement conversation");
        }
        assert_eq!(
            store.read_native_purge_op_state(&req).unwrap(),
            Some(NativePurgeOpState::Completed)
        );

        // Replaying the same completed operation_id succeeds with Purged even
        // when a brand-new worker is now active on the account.
        let _new_launch = store.begin_account_worker("sess-new", &account).unwrap();
        let replayed = store.purge_native_conversation_fenced(&req).unwrap();
        assert!(matches!(
            replayed,
            NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
                outcome: NativeConversationPurgeOutcome::Purged,
                ..
            })
        ));

        drop(guard);
        assert!(store.ensure_no_native_purge_active(&account).is_ok());
    }

    #[test]
    fn purge_journal_rejects_fifo_without_blocking_and_preserves_hardlink_temp_targets() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();
        let ops_dir = store.auth_base.join(PURGE_OPS_DIR);
        fs::create_dir_all(&ops_dir).unwrap();

        // R3-F8: A FIFO placed at the op journal path must fail immediately via
        // O_NONBLOCK without hanging while holding `auth_candidates`.
        let req_fifo = NativeConversationPurgeRequest {
            operation_id: "op-fifo".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            source_session_id: "sess-deleted".into(),
            native_conversation_id: conv_id.clone(),
            attempt: 1,
        };
        let fifo_path = ops_dir.join(op_journal_filename(&req_fifo.operation_id));
        let ops_fd = rustix::fs::open(
            &ops_dir,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .unwrap();
        rustix::fs::mknodat(
            &ops_fd,
            fifo_path.file_name().unwrap(),
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_bits_truncate(0o600),
            0,
        )
        .unwrap();
        assert!(
            store.read_native_purge_op_state(&req_fifo).is_err(),
            "FIFO at purge journal path must fail nonblockingly as non-regular file"
        );

        // R3-F8: A preexisting hard link at the old predictable `.tmp.<pid>` name
        // must never be truncated or modified by write_purge_op_journal.
        let req_link = NativeConversationPurgeRequest {
            operation_id: "op-hardlink".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            source_session_id: "sess-deleted".into(),
            native_conversation_id: conv_id,
            attempt: 1,
        };
        let outside = dir.path().join("victim.txt");
        fs::write(&outside, b"do-not-truncate").unwrap();
        let predictable_tmp = ops_dir.join(format!(
            "{}.tmp.{}",
            op_journal_filename(&req_link.operation_id),
            std::process::id()
        ));
        fs::hard_link(&outside, &predictable_tmp).unwrap();
        write_purge_op_journal(&store.auth_base, &req_link, NativePurgeOpState::Started).unwrap();
        assert_eq!(
            fs::read(&outside).unwrap(),
            b"do-not-truncate",
            "O_EXCL unique temp file must never truncate a preexisting hard link"
        );
        assert_eq!(
            store.read_native_purge_op_state(&req_link).unwrap(),
            Some(NativePurgeOpState::Started)
        );
    }

    #[test]
    fn monotonic_attempt_fence_blocks_superseded_purge_and_recovery_syncs_absent_parents() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();
        let scoped = store.for_account(&account).unwrap();
        let agy_root = scoped
            .native_profile_root("antigravity")
            .join("home/.gemini/antigravity-cli");
        fs::create_dir_all(agy_root.join("conversations")).unwrap();
        fs::create_dir_all(agy_root.join("annotations")).unwrap();
        fs::create_dir_all(agy_root.join("brain")).unwrap();
        let db = agy_root.join("conversations").join(format!("{conv_id}.db"));
        fs::write(&db, b"sqlite-main").unwrap();

        let req1 = NativeConversationPurgeRequest {
            operation_id: "op-fenced-1".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            source_session_id: "sess-deleted".into(),
            native_conversation_id: conv_id.clone(),
            attempt: 1,
        };
        let req2 = NativeConversationPurgeRequest {
            attempt: 2,
            ..req1.clone()
        };

        // R3-F1: Attempt 1 arrives, then Attempt 2 supersedes it before Attempt 1 runs.
        assert!(store.fence_native_purge_attempt(&req1.operation_id, req1.attempt));
        assert!(store.fence_native_purge_attempt(&req2.operation_id, req2.attempt));
        assert!(!store.fence_native_purge_attempt(&req1.operation_id, req1.attempt));
        let _guard = store.acquire_native_purge_guard(&account);
        let superseded = store.purge_native_conversation_fenced(&req1).unwrap();
        assert!(
            matches!(superseded, NativePurgeDispatchResult::Uncertain(_)),
            "superseded attempt 1 must return Uncertain without unlinking: {superseded:?}"
        );
        assert!(db.exists(), "superseded attempt 1 must not unlink files");

        // R3-F6: Simulate an interrupted `Started` purge where all target files
        // were already unlinked before parent fsyncs ran; recovery verifies
        // absence, syncs existing parents, and records Completed.
        write_purge_op_journal(&store.auth_base, &req2, NativePurgeOpState::Started).unwrap();
        fs::remove_file(&db).unwrap();
        let recovered = store.purge_native_conversation_fenced(&req2).unwrap();
        assert!(matches!(
            recovered,
            NativePurgeDispatchResult::Observation(NativeConversationPurgeObservation {
                outcome: NativeConversationPurgeOutcome::Purged,
                ..
            })
        ));
        assert_eq!(
            store.read_native_purge_op_state(&req2).unwrap(),
            Some(NativePurgeOpState::Completed)
        );

        // R4-F4: Atomic queued->started transition rejects superseded attempt and
        // forbids publishing Busy once superseded or started.
        let op_atomic = "op-fenced-atomic-r4f4";
        assert!(store.fence_native_purge_attempt(op_atomic, 1));
        assert!(store.can_publish_native_purge_busy(op_atomic, 1));
        assert!(store.fence_native_purge_attempt(op_atomic, 2));
        assert!(!store.can_publish_native_purge_busy(op_atomic, 1));
        assert!(!store.try_commit_native_purge_started(op_atomic, 1));
        assert!(store.can_publish_native_purge_busy(op_atomic, 2));
        assert!(store.try_commit_native_purge_started(op_atomic, 2));
        assert!(!store.can_publish_native_purge_busy(op_atomic, 2));
        // A later attempt 3 after Started still cannot publish Busy.
        assert!(store.fence_native_purge_attempt(op_atomic, 3));
        assert!(!store.can_publish_native_purge_busy(op_atomic, 3));
    }

    /// A portable login has no `native/home`: each conversation stays in the
    /// home of the credential generation it started in.
    #[test]
    fn purge_removes_a_conversation_from_the_home_of_a_portable_generation() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();
        let other = uuid::Uuid::new_v4().to_string();
        let runtime = store
            .for_account(&account)
            .unwrap()
            .auth_provider_root("antigravity")
            .join("runtime");
        let home = |generation: &str| {
            runtime.join(format!(
                "generations/{generation}/home/.gemini/antigravity-cli"
            ))
        };
        let files = |generation: &str, id: &str| {
            [
                home(generation).join(format!("conversations/{id}.db")),
                home(generation).join(format!("conversations/{id}.db-wal")),
                home(generation).join(format!("annotations/{id}.pbtxt")),
                home(generation).join(format!("brain/{id}/step/output.txt")),
            ]
        };
        let purged = [files("3", &conv_id), files("894", &conv_id)].concat();
        let kept = [files("3", &other), files("894", &other)].concat();
        write_artifacts(&purged, b"deleted conversation");
        write_artifacts(&kept, b"other conversation");
        let token = home("894").join("antigravity-oauth-token");
        fs::write(&token, b"fixture").unwrap();
        fs::create_dir_all(home("901")).unwrap();
        std::os::unix::fs::symlink("generations/894", runtime.join("current")).unwrap();

        let request = NativeConversationPurgeRequest {
            operation_id: "op-portable".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            source_session_id: "sess-deleted".into(),
            native_conversation_id: conv_id,
            attempt: 1,
        };
        let _guard = store.acquire_native_purge_guard(&account);
        let detail = |request: &NativeConversationPurgeRequest| {
            let NativePurgeDispatchResult::Observation(observation) =
                store.purge_native_conversation_fenced(request).unwrap()
            else {
                panic!("expected an observation");
            };
            assert_eq!(observation.outcome, NativeConversationPurgeOutcome::Purged);
            observation.detail.unwrap()
        };
        assert_eq!(
            detail(&request),
            "absent from all homes; removed from 2 homes"
        );
        assert!(purged.iter().all(|path| !path.exists()));
        assert!(kept.iter().all(|path| path.exists()));
        assert!(token.exists());

        // `Completed` by a release that read `native/home` only proves nothing
        // about the other homes. It is checked again, and never reports busy.
        write_artifacts(&purged, b"left by an older release");
        let journal = store
            .auth_base
            .join(PURGE_OPS_DIR)
            .join(op_journal_filename(&request.operation_id));
        let current = fs::read_to_string(&journal).unwrap();
        fs::write(&journal, current.replace("\"schema\":2", "\"schema\":1")).unwrap();
        assert_eq!(
            store.read_native_purge_op_state(&request).unwrap(),
            Some(NativePurgeOpState::Started)
        );
        let second = NativeConversationPurgeRequest {
            attempt: 2,
            ..request
        };
        assert_eq!(
            detail(&second),
            "absent from all homes; removed from 2 homes"
        );
        assert!(purged.iter().all(|path| !path.exists()));
        assert_eq!(
            store.read_native_purge_op_state(&second).unwrap(),
            Some(NativePurgeOpState::Completed)
        );
    }

    #[test]
    fn a_refused_home_leaves_the_conversation_in_every_home() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let conv_id = uuid::Uuid::new_v4().to_string();
        let scoped = store.for_account(&account).unwrap();
        let generations = scoped
            .auth_provider_root("antigravity")
            .join("runtime/generations");
        let db = generations.join(format!(
            "3/home/.gemini/antigravity-cli/conversations/{conv_id}.db"
        ));
        write_artifacts([&db], b"kept");
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(generations.join("4")).unwrap();
        std::os::unix::fs::symlink(outside.path(), generations.join("4/home")).unwrap();
        assert!(
            scoped
                .purge_antigravity_conversation_confined(&conv_id)
                .is_err()
        );
        assert!(db.exists());
    }
}
