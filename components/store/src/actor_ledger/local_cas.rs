//! A stage holds a shared lock on the published inode through K1. The
//! directory lock closes the race between looking up an inode and pinning
//! it, and lets a backup protect even objects it has yet to enumerate.
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Result, ensure};
use rusqlite::Connection;
use tempfile::NamedTempFile;

use crate::digest::hex_sha256;

pub(super) const GRACE_MS: i64 = 7 * 86_400_000;
const GRACE: Duration = Duration::from_millis(GRACE_MS.unsigned_abs());

#[derive(Clone)]
pub struct LocalCas {
    root: PathBuf,
}

/// Unforgeable handoff from a successful publication to the ledger.
pub struct ObjectRef {
    root: PathBuf,
    digest: String,
    pin: File,
}

impl ObjectRef {
    pub fn digest(&self) -> &str {
        &self.digest
    }
}

fn valid_digest(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

impl LocalCas {
    pub(super) fn open(home: &Path) -> Result<Self> {
        let root = home.join("objects");
        match fs::DirBuilder::new().mode(0o700).create(&root) {
            Ok(()) => File::open(home)?.sync_all()?,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        let meta = fs::symlink_metadata(&root)?;
        ensure!(
            meta.is_dir()
                && meta.mode() & 0o7777 == 0o700
                && meta.uid() == rustix::process::geteuid().as_raw(),
            "invalid CAS directory"
        );
        Ok(Self { root })
    }

    /// For a process that only reads. Creates and checks nothing.
    #[must_use]
    pub fn reader(home: &Path) -> Self {
        Self {
            root: home.join("objects"),
        }
    }

    pub(super) fn snapshot_pin(&self) -> Result<File> {
        let dir = File::open(&self.root)?;
        dir.lock_shared()?;
        Ok(dir)
    }

    pub(crate) fn object(&self, digest: &str) -> Result<File> {
        ensure!(valid_digest(digest), "invalid object digest");
        let f = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.root.join(digest))?;
        ensure!(f.metadata()?.is_file(), "invalid CAS object");
        Ok(f)
    }

    pub fn read(&self, digest: &str) -> Result<Vec<u8>> {
        self.verified(digest)?
            .ok_or_else(|| anyhow::anyhow!("CAS digest mismatch"))
    }

    fn verified(&self, digest: &str) -> Result<Option<Vec<u8>>> {
        #[cfg(test)]
        crate::store::preferences::faults::hit("whole image read")?;
        let mut data = Vec::new();
        self.object(digest)?.read_to_end(&mut data)?;
        Ok((hex_sha256(&data) == digest).then_some(data))
    }

    /// Only an absent file or a digest mismatch counts as a lost Object.
    pub(crate) fn read_for_restore(&self, digest: &str) -> Result<Option<Vec<u8>>> {
        match self.verified(digest) {
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
            {
                ensure!(self.root.metadata()?.is_dir(), "invalid CAS directory");
                Ok(None)
            }
            result => result,
        }
    }

    pub fn stage(&self, bytes: &[u8]) -> Result<ObjectRef> {
        let dir = self.snapshot_pin()?;
        let mut tmp = NamedTempFile::with_prefix_in(".stage-", &self.root)?;
        tmp.write_all(bytes)?;
        let digest = hex_sha256(bytes);
        tmp.as_file().sync_all()?;
        #[cfg(test)]
        super::tests::crash_at("file-sync");
        // Never replace an inode another transition may have pinned.
        let pin = match tmp.persist_noclobber(self.root.join(&digest)) {
            Ok(file) => file,
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
                self.read(&digest)?;
                let file = self.object(&digest)?;
                file.set_modified(SystemTime::now())?;
                file.sync_all()?;
                file
            }
            Err(e) => return Err(e.error.into()),
        };
        #[cfg(test)]
        super::tests::crash_at("publish");
        pin.lock_shared()?;
        dir.sync_all()?;
        #[cfg(test)]
        super::tests::crash_at("dir-sync");
        Ok(ObjectRef {
            root: self.root.clone(),
            digest,
            pin,
        })
    }

    /// Pin an Object that was published before, without writing or reading it.
    pub(super) fn pin(&self, digest: &str) -> Result<ObjectRef> {
        let _dir = self.snapshot_pin()?;
        let pin = self.object(digest)?;
        pin.lock_shared()?;
        Ok(ObjectRef {
            root: self.root.clone(),
            digest: digest.to_owned(),
            pin,
        })
    }

    pub(super) fn check_home(&self, object: &ObjectRef) -> Result<()> {
        ensure!(object.root == self.root, "object staged in another Home");
        // A restore can replace the directory at the same pathname while
        // a peer still holds a handle to an inode in the old directory.
        let pinned = object.pin.metadata()?;
        let current = fs::symlink_metadata(self.root.join(&object.digest))?;
        ensure!(
            (pinned.dev(), pinned.ino()) == (current.dev(), current.ino()),
            "stale CAS publication"
        );
        Ok(())
    }

    pub(super) fn collect(&self, db: &Connection) -> Result<usize> {
        let dir = File::open(&self.root)?;
        let mut removed = 0;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !valid_digest(name) && !name.starts_with(".stage-") {
                continue;
            }
            match dir.try_lock() {
                Ok(()) => (),
                Err(std::fs::TryLockError::WouldBlock) => break,
                Err(e) => return Err(e.into()),
            }
            // A temp file enumerated before taking the lock may have
            // become a publication or been discarded in the meantime.
            let file = match File::options()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(entry.path())
            {
                Ok(file) => file,
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    dir.unlock()?;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let old = SystemTime::now()
                .duration_since(file.metadata()?.modified()?)
                .is_ok_and(|age| age >= GRACE);
            if old
                && file.try_lock().is_ok()
                && !db.query_row(
                    // A released Object stays counted for its own grace period.
                    "SELECT EXISTS(SELECT 1 FROM objects WHERE digest=? AND refcount>0)",
                    [name],
                    |row| row.get::<_, bool>(0),
                )?
            {
                fs::remove_file(entry.path())?;
                removed += 1;
            }
            dir.unlock()?;
        }
        if removed != 0 {
            dir.sync_all()?;
        }
        Ok(removed)
    }
}
