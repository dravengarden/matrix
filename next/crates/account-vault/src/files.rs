use anyhow::{Context, Result, anyhow, ensure};
use rustix::fs::{FlockOperation, Mode, OFlags, fchmod, flock, mkdirat, open, openat};
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};
use zeroize::Zeroizing;

/// A real directory for this user only; a link in its place is refused.
pub(crate) fn private_directory(path: &Path) -> Result<()> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = path.parent().context("directory has no parent")?;
    let name = path.file_name().context("directory has no name")?;
    let parent = open(parent, flags, Mode::empty())?;
    match mkdirat(&parent, name, Mode::RWXU) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => {}
        Err(error) => return Err(error.into()),
    }
    let directory =
        openat(&parent, name, flags, Mode::empty()).context("opening private directory")?;
    fchmod(&directory, Mode::RWXU)?;
    Ok(())
}

/// The lock of the one service that may write here. Unlocked explicitly: a
/// child between fork and exec still holds the same open file.
pub(crate) struct Owner(File);

impl Owner {
    pub fn take(root: &Path) -> Result<Self> {
        let file = private()
            .create(true)
            .truncate(false)
            .open(root.join("owner.lock"))?;
        flock(&file, FlockOperation::NonBlockingLockExclusive)
            .context("the vault belongs to another running service")?;
        Ok(Self(file))
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

fn private() -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(OFlags::NOFOLLOW.bits() as i32);
    options
}

pub(crate) fn key(path: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new([0; 32]);
    if path.try_exists()? {
        ensure!(
            path.symlink_metadata()?.is_file(),
            "vault key is not a file"
        );
        let bytes = Zeroizing::new(fs::read(path)?);
        ensure!(bytes.len() == key.len(), "vault key has invalid length");
        key.copy_from_slice(&bytes);
        fs::set_permissions(path, Permissions::from_mode(0o600))?;
    } else {
        getrandom::fill(&mut *key).map_err(|_| anyhow!("randomness unavailable"))?;
        write(path, &*key)?;
    }
    Ok(key)
}

/// Complete and durable, or not there at all: file, name and directory.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().context("file has no parent")?;
    let name = path.file_name().context("file has no name")?;
    let partial = parent.join(format!(
        ".{}.{}.{}.partial",
        name.to_string_lossy(),
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = private().create_new(true).open(&partial)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&partial, path));
    if let Err(error) = written {
        let _ = fs::remove_file(&partial);
        return Err(error.into());
    }
    File::open(parent)?.sync_all()?;
    Ok(())
}
