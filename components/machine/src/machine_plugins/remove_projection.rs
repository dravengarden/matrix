//! Remove a Machine-owned credential projection, including read-only caches.
//! Directory permissions change through opened descriptors; symlinks are only
//! unlinked, and file permissions (including external hard links) never change.

use anyhow::{Result, ensure};
use rustix::fd::AsFd;
use rustix::fs::{AtFlags, Dir, Mode, OFlags, fchmod, fstat, open, openat, unlinkat};
use rustix::io::Errno;
use std::path::Path;

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) fn remove(path: &Path) -> Result<()> {
    remove_checked(path, &|| Ok(()))
}

pub(super) fn remove_checked(path: &Path, checkpoint: &impl Fn() -> Result<()>) -> Result<()> {
    let parent = match open(
        path.parent()
            .ok_or_else(|| anyhow::anyhow!("projection parent missing"))?,
        DIRECTORY,
        Mode::empty(),
    ) {
        Ok(parent) => parent,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let name = path
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("projection name missing"))?;
    let device = fstat(&parent)?.st_dev;
    remove_entry(&parent, name, device, 0, checkpoint)
}

/// Remove `leaf` below every real `accounts/<account>/providers/<provider>`
/// directory of `base` whose account name `account` admits (only `provider`
/// when given). Traversal runs from opened descriptors and never follows a
/// symlink at any level. A symlinked or non-directory account, providers or
/// provider level is refused (a later credential apply must never write
/// through it); a symlinked `leaf` is only unlinked. Enumeration failures
/// propagate; `checkpoint` runs before every removed entry. Each visited
/// Provider directory is synced afterwards (also when `leaf` was already
/// absent), so a removal is durable before the caller records it.
pub(super) fn remove_below_named_providers(
    base: &Path,
    account: &dyn Fn(&str) -> bool,
    (leaf, provider): (&str, Option<&str>),
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<()> {
    visit_named_providers(base, account, provider, &mut |directory| {
        let device = fstat(directory)?.st_dev;
        remove_entry(directory, leaf, device, 0, &checkpoint)?;
        rustix::fs::fsync(directory)?;
        Ok(())
    })
}

/// Refuse while `leaf` exists below any provider directory
/// [`remove_below_named_providers`] visits.
pub(super) fn ensure_absent_below_named_providers(
    base: &Path,
    account: &dyn Fn(&str) -> bool,
    (leaf, provider): (&str, Option<&str>),
) -> Result<()> {
    visit_named_providers(
        base,
        account,
        provider,
        &mut |directory| match rustix::fs::statat(directory, leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => Ok(()),
            Ok(_) => anyhow::bail!("private credential copies remain"),
            Err(error) => Err(error.into()),
        },
    )
}

/// Refuse unless every Provider directory [`remove_below_named_providers`]
/// would visit for `provider` is reachable without following a symlink and
/// `leaf` below it is absent, or with `empty_directory` a real, empty
/// directory. The same descriptor traversal as cleanup, so a tree cleanup
/// would refuse is refused before an uninstall begins.
pub(super) fn ensure_clear_below_named_providers(
    base: &Path,
    provider: &str,
    leaf: &str,
    empty_directory: bool,
) -> Result<()> {
    visit_named_providers(base, &|_| true, Some(provider), &mut |directory| {
        ensure_clear(directory, leaf, empty_directory)
    })
}

/// `leaf` below `directory` is absent, or with `empty_directory` a real,
/// empty directory; never followed.
fn ensure_clear(directory: impl AsFd, leaf: &str, empty_directory: bool) -> Result<()> {
    match rustix::fs::statat(&directory, leaf, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(stat)
            if empty_directory
                && rustix::fs::FileType::from_raw_mode(stat.st_mode)
                    == rustix::fs::FileType::Directory =>
        {
            let child = openat(&directory, leaf, DIRECTORY, Mode::empty())?;
            if entries(&child)?.is_empty() {
                return Ok(());
            }
        }
        Ok(_) => {}
    }
    anyhow::bail!("Revoke named Provider account projections before uninstalling this Plugin")
}

/// Refuse unless `leaf` below `base`'s own `providers/<provider>` directory is
/// absent or a real, empty directory, looked up without following a link.
pub(super) fn ensure_empty_below_provider(base: &Path, provider: &str, leaf: &str) -> Result<()> {
    let base = match open(base, DIRECTORY, Mode::empty()) {
        Ok(base) => base,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let Some(providers) = enrolled_child(&base, "providers")? else {
        return Ok(());
    };
    let Some(provider) = enrolled_child(&providers, provider)? else {
        return Ok(());
    };
    ensure_clear(&provider, leaf, true)
}

/// Refuse unless `base`'s own `providers/<provider>` directory is absent or
/// reachable without following a symlink, as [`remove_below_provider`] needs.
pub(super) fn ensure_provider_traversable(base: &Path, provider: &str) -> Result<()> {
    let base = match open(base, DIRECTORY, Mode::empty()) {
        Ok(base) => base,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if let Some(providers) = enrolled_child(&base, "providers")? {
        enrolled_child(&providers, provider)?;
    }
    Ok(())
}

/// Remove `leaf` below `base`'s own `providers/<provider>` directory from
/// opened descriptors; a linked level is refused, a linked `leaf` unlinked.
pub(super) fn remove_below_provider(base: &Path, provider: &str, leaf: &str) -> Result<()> {
    let base = match open(base, DIRECTORY, Mode::empty()) {
        Ok(base) => base,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let Some(providers) = enrolled_child(&base, "providers")? else {
        return Ok(());
    };
    let Some(provider) = enrolled_child(&providers, provider)? else {
        return Ok(());
    };
    let device = fstat(&provider)?.st_dev;
    remove_entry(&provider, leaf, device, 0, &|| Ok(()))
}

/// Kernel mount identity of an opened directory descriptor on Linux
/// (`/proc/self/fdinfo/<fd>` `mnt_id:`), preventing traversal across both
/// cross-device mounts and same-device bind mounts.
#[cfg(target_os = "linux")]
fn fd_mount_id(fd: impl AsFd) -> Result<u64> {
    use std::os::fd::AsRawFd as _;
    let path = format!("/proc/self/fdinfo/{}", fd.as_fd().as_raw_fd());
    let text = std::fs::read_to_string(&path)?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("mnt_id:") {
            return rest
                .trim()
                .parse::<u64>()
                .map_err(|error| anyhow::anyhow!("invalid fdinfo mnt_id: {error}"));
        }
    }
    anyhow::bail!("fdinfo {path} missing mnt_id")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MountPin {
    device: rustix::fs::Dev,
    #[cfg(target_os = "linux")]
    mount_id: u64,
}

impl MountPin {
    pub(super) fn of(fd: impl AsFd) -> Result<Self> {
        let device = fstat(&fd)?.st_dev;
        #[cfg(target_os = "linux")]
        let mount_id = fd_mount_id(&fd)?;
        Ok(Self {
            device,
            #[cfg(target_os = "linux")]
            mount_id,
        })
    }

    pub(super) fn device(&self) -> rustix::fs::Dev {
        self.device
    }

    #[cfg(test)]
    pub(super) fn with_mismatched_mount_for_test(mut self) -> Self {
        #[cfg(target_os = "linux")]
        {
            self.mount_id = self.mount_id.wrapping_add(1);
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.device = self.device.wrapping_add(1);
        }
        self
    }

    pub(super) fn verify(&self, fd: impl AsFd) -> Result<()> {
        ensure!(
            fstat(&fd)?.st_dev == self.device,
            "projection crosses a filesystem boundary"
        );
        #[cfg(target_os = "linux")]
        ensure!(
            fd_mount_id(&fd)? == self.mount_id,
            "projection crosses a mount boundary"
        );
        Ok(())
    }
}

/// Verify a non-directory entry (regular file, symlink, etc., including
/// non-UTF-8 names) stays on the pinned device and kernel mount, including
/// guarding against same-device single-entry bind mounts on Linux.
pub(super) fn verify_entry_mount(
    parent: impl AsFd,
    name: impl rustix::path::Arg,
    pin: MountPin,
) -> Result<()> {
    let name = name.into_c_str()?;
    let name = name.as_ref();
    #[cfg(target_os = "linux")]
    {
        let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = match openat(parent, name, flags, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            fstat(&fd)?.st_dev == pin.device,
            "entry {name:?} crosses a filesystem boundary"
        );
        ensure!(
            fd_mount_id(&fd)? == pin.mount_id,
            "entry {name:?} crosses a mount boundary"
        );
    }
    #[cfg(not(target_os = "linux"))]
    {
        match rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(meta) => ensure!(
                meta.st_dev == pin.device,
                "entry {name:?} crosses a filesystem boundary"
            ),
            Err(Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn ensure_single_normal_segment(segment: &str, label: &str) -> Result<()> {
    ensure!(
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && !segment.contains('/')
            && !segment.contains('\0'),
        "invalid {label} path segment"
    );
    Ok(())
}

fn owned_enrolled_child_pinned(
    parent: impl AsFd,
    name: &str,
    owner_uid: u32,
    pin: MountPin,
) -> Result<Option<rustix::fd::OwnedFd>> {
    let Some(child) = enrolled_child_pinned(parent, name, pin)? else {
        return Ok(None);
    };
    let meta = fstat(&child)?;
    ensure!(
        meta.st_uid == owner_uid,
        "confined directory {name:?} is not owned by this user"
    );
    Ok(Some(child))
}

/// Open `base/accounts/<account>/providers/<provider>` component-by-component
/// with `openat(O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)` starting from `base`,
/// checking owner UID and pinned mount identity at every step.
pub(super) fn open_named_provider_pinned(
    base: &Path,
    account: &str,
    provider: &str,
    owner_uid: u32,
) -> Result<Option<(rustix::fd::OwnedFd, MountPin)>> {
    ensure_single_normal_segment(account, "account")?;
    ensure_single_normal_segment(provider, "provider")?;
    let base_fd = match open(base, DIRECTORY, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let base_meta = fstat(&base_fd)?;
    ensure!(
        base_meta.st_uid == owner_uid,
        "confined auth base is not owned by this user"
    );
    let pin = MountPin::of(&base_fd)?;
    let Some(accounts) = owned_enrolled_child_pinned(&base_fd, "accounts", owner_uid, pin)? else {
        return Ok(None);
    };
    let Some(account_dir) = owned_enrolled_child_pinned(&accounts, account, owner_uid, pin)? else {
        return Ok(None);
    };
    let Some(providers) = owned_enrolled_child_pinned(&account_dir, "providers", owner_uid, pin)?
    else {
        return Ok(None);
    };
    let Some(provider_dir) = owned_enrolled_child_pinned(&providers, provider, owner_uid, pin)?
    else {
        return Ok(None);
    };
    Ok(Some((provider_dir, pin)))
}

fn enrolled_child_pinned(
    parent: impl AsFd,
    name: impl rustix::path::Arg,
    pin: MountPin,
) -> Result<Option<rustix::fd::OwnedFd>> {
    let Some(child) = enrolled_child(parent, name)? else {
        return Ok(None);
    };
    pin.verify(&child)?;
    Ok(Some(child))
}

fn remove_entry_pinned(
    parent: impl AsFd,
    name: impl rustix::path::Arg,
    pin: MountPin,
    depth: usize,
) -> Result<()> {
    ensure!(depth < 256, "projection nesting limit exceeded");
    let name = name.into_c_str()?;
    let name = name.as_ref();
    let directory = match openat(&parent, name, DIRECTORY, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => return Ok(()),
        Err(Errno::NOTDIR | Errno::LOOP) => {
            unlinkat(parent, name, AtFlags::empty())?;
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    pin.verify(&directory)?;
    let metadata = fstat(&directory)?;
    let mode = Mode::from_raw_mode(metadata.st_mode);
    fchmod(&directory, mode | Mode::RWXU)?;
    for attempt in 1.. {
        for child in entries(&directory)? {
            remove_entry_pinned(&directory, child.as_c_str(), pin, depth + 1)?;
        }
        match unlinkat(&parent, name, AtFlags::REMOVEDIR) {
            Ok(()) | Err(Errno::NOENT) => return Ok(()),
            Err(Errno::NOTEMPTY) if attempt < REMOVE_ATTEMPTS => {}
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!("the removal loop returns")
}

/// Remove every entry matching `predicate` below
/// `base/accounts/<account>/providers/<provider>/native` strictly through
/// opened `NOFOLLOW` descriptors pinned to `base`'s device and kernel mount
/// ID. Refuses any intermediate symlink, non-directory, or mount crossing,
/// verifies no matching entries remain, and fsyncs the pinned `native`
/// descriptor before returning.
pub(super) fn remove_matching_below_named_native(
    base: &Path,
    account: &str,
    provider: &str,
    predicate: impl Fn(&str) -> bool,
) -> Result<()> {
    let base = match open(base, DIRECTORY, Mode::empty()) {
        Ok(base) => base,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let pin = MountPin::of(&base)?;
    let Some(accounts) = enrolled_child_pinned(&base, "accounts", pin)? else {
        return Ok(());
    };
    let Some(account_dir) = enrolled_child_pinned(&accounts, account, pin)? else {
        return Ok(());
    };
    let Some(providers) = enrolled_child_pinned(&account_dir, "providers", pin)? else {
        return Ok(());
    };
    let Some(provider_dir) = enrolled_child_pinned(&providers, provider, pin)? else {
        return Ok(());
    };
    let Some(native) = enrolled_child_pinned(&provider_dir, "native", pin)? else {
        return Ok(());
    };
    for name in entries(&native)? {
        if name.to_str().is_ok_and(&predicate) {
            remove_entry_pinned(&native, name.as_c_str(), pin, 0)?;
        }
    }
    for remaining in entries(&native)? {
        ensure!(
            !remaining.to_str().is_ok_and(&predicate),
            "account projection entries remain after removal"
        );
    }
    rustix::fs::fsync(&native)?;
    Ok(())
}

/// Convenience wrapper for removing a single named leaf under `native/`.
#[cfg(test)]
pub(super) fn remove_below_named_native(
    base: &Path,
    account: &str,
    provider: &str,
    leaf: &str,
) -> Result<()> {
    remove_matching_below_named_native(base, account, provider, |name| name == leaf)
}

fn visit_named_providers(
    base: &Path,
    account: &dyn Fn(&str) -> bool,
    provider: Option<&str>,
    visit: &mut dyn FnMut(&rustix::fd::OwnedFd) -> Result<()>,
) -> Result<()> {
    let base = match open(base, DIRECTORY, Mode::empty()) {
        Ok(base) => base,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    // A linked accounts root is refused, never treated as absent.
    let Some(accounts) = enrolled_child(&base, "accounts")? else {
        return Ok(());
    };
    for name in entries(&accounts)? {
        if !name.to_str().is_ok_and(account) {
            continue;
        }
        let Some(root) = enrolled_child(&accounts, name.as_c_str())? else {
            continue;
        };
        let Some(providers) = enrolled_child(&root, "providers")? else {
            continue;
        };
        // A named Provider is looked up, never matched bytewise: on a
        // case-insensitive filesystem the lookup also finds a case alias.
        if let Some(only) = provider {
            if let Some(directory) = enrolled_child(&providers, only)? {
                visit(&directory)?;
            }
            continue;
        }
        for name in entries(&providers)? {
            if let Some(directory) = enrolled_child(&providers, name.as_c_str())? {
                visit(&directory)?;
            }
        }
    }
    Ok(())
}

/// A real child directory or `None` when absent; a symlink or another file
/// type where an enrolled account directory belongs is refused.
fn enrolled_child(
    parent: impl AsFd,
    name: impl rustix::path::Arg,
) -> Result<Option<rustix::fd::OwnedFd>> {
    match openat(parent, name, DIRECTORY, Mode::empty()) {
        Ok(directory) => Ok(Some(directory)),
        Err(Errno::NOENT) => Ok(None),
        Err(Errno::NOTDIR | Errno::LOOP) => {
            anyhow::bail!("a Provider account directory is a symlink or not a directory")
        }
        Err(error) => Err(error.into()),
    }
}

/// The names in a directory, excluding `.` and `..`.
fn entries(directory: impl AsFd) -> Result<Vec<std::ffi::CString>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn remove_entry(
    parent: impl AsFd,
    name: impl rustix::path::Arg,
    device: rustix::fs::Dev,
    depth: usize,
    checkpoint: &impl Fn() -> Result<()>,
) -> Result<()> {
    checkpoint()?;
    ensure!(depth < 256, "projection nesting limit exceeded");
    let name = name.into_c_str()?;
    let name = name.as_ref();
    {
        let directory = match openat(&parent, name, DIRECTORY, Mode::empty()) {
            Ok(directory) => directory,
            Err(Errno::NOENT) => return Ok(()),
            Err(Errno::NOTDIR | Errno::LOOP) => {
                // A symlink is never opened or chmod'ed, even when dangling.
                unlinkat(parent, name, AtFlags::empty())?;
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let metadata = fstat(&directory)?;
        ensure!(
            metadata.st_dev == device,
            "projection crosses a filesystem boundary"
        );
        let mode = Mode::from_raw_mode(metadata.st_mode);
        fchmod(&directory, mode | Mode::RWXU)?;
        // A process still writing below (a live Provider worker whose home
        // this is) can add entries after they were listed: list again and
        // retry, a bounded number of times, instead of abandoning the rest.
        for attempt in 1.. {
            for child in entries(&directory)? {
                remove_entry(&directory, child.as_c_str(), device, depth + 1, checkpoint)?;
            }
            checkpoint()?;
            match unlinkat(&parent, name, AtFlags::REMOVEDIR) {
                Ok(()) | Err(Errno::NOENT) => return Ok(()),
                Err(Errno::NOTEMPTY) if attempt < REMOVE_ATTEMPTS => {}
                Err(error) => return Err(error.into()),
            }
        }
        unreachable!("the removal loop returns")
    }
}

/// Listing passes over one directory before an entry that keeps appearing
/// fails the removal (it is retried by the next credential reconciliation).
const REMOVE_ATTEMPTS: usize = 8;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn removes_readonly_go_cache_without_touching_external_links() {
        let root = tempfile::tempdir().unwrap();
        let external = root.path().join("external");
        fs::create_dir(&external).unwrap();
        fs::write(external.join("secret"), b"unread").unwrap();
        fs::set_permissions(external.join("secret"), fs::Permissions::from_mode(0o400)).unwrap();
        let projection = root.path().join("runtime");
        let cache = projection.join("home/go/pkg/mod/example@v1");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("source"), b"cache").unwrap();
        fs::hard_link(external.join("secret"), cache.join("hardlink")).unwrap();
        symlink(&external, cache.join("symlink")).unwrap();
        symlink("missing", cache.join("dangling")).unwrap();
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o555)).unwrap();
        remove(&projection).unwrap();
        assert!(!projection.exists());
        assert_eq!(fs::read(external.join("secret")).unwrap(), b"unread");
        assert_eq!(
            fs::metadata(external.join("secret"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o400
        );
        remove(&projection).unwrap();
    }

    #[test]
    fn entries_written_during_the_removal_are_removed_too() {
        let root = tempfile::tempdir().unwrap();
        let projection = root.path().join("runtime");
        let home = projection.join("generations/9/home/.codex");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("auth.json"), b"secret").unwrap();
        // A live writer adds a file below `home` after it was listed, the
        // first time the checkpoint before its directory removal runs.
        let written = std::cell::Cell::new(false);
        let late = home.join("sessions-rollout.jsonl");
        remove_checked(&projection, &|| {
            if !written.get() && home.join("auth.json").symlink_metadata().is_err() && home.exists()
            {
                written.set(true);
                fs::write(&late, b"late").unwrap();
            }
            Ok(())
        })
        .unwrap();
        assert!(written.get());
        assert!(!projection.exists());
    }

    #[test]
    fn remove_below_named_native_refuses_intermediate_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let victim = root
            .path()
            .join("accounts/victim/providers/antigravity/native/home");
        fs::create_dir_all(&victim).unwrap();
        fs::write(victim.join("keep"), b"victim-data").unwrap();

        let attacker_providers = root.path().join("accounts/attacker/providers");
        fs::create_dir_all(&attacker_providers).unwrap();
        symlink(
            root.path().join("accounts/victim/providers/antigravity"),
            attacker_providers.join("antigravity"),
        )
        .unwrap();
        assert!(remove_below_named_native(root.path(), "attacker", "antigravity", "home").is_err());
        assert!(victim.join("keep").exists());

        // Symlink at `native` level is also refused.
        let attacker2 = root.path().join("accounts/attacker2/providers/antigravity");
        fs::create_dir_all(&attacker2).unwrap();
        symlink(
            root.path()
                .join("accounts/victim/providers/antigravity/native"),
            attacker2.join("native"),
        )
        .unwrap();
        assert!(
            remove_below_named_native(root.path(), "attacker2", "antigravity", "home").is_err()
        );
        assert!(victim.join("keep").exists());

        // Real hierarchy removes `home` cleanly and is idempotent.
        remove_below_named_native(root.path(), "victim", "antigravity", "home").unwrap();
        assert!(!victim.exists());
        remove_below_named_native(root.path(), "victim", "antigravity", "home").unwrap();
    }

    #[test]
    fn root_symlink_is_unlinked_without_following_it() {
        let root = tempfile::tempdir().unwrap();
        let external = root.path().join("external");
        fs::create_dir(&external).unwrap();
        fs::write(external.join("keep"), b"keep").unwrap();
        let projection = root.path().join("runtime");
        symlink(&external, &projection).unwrap();
        remove(&projection).unwrap();
        assert!(projection.symlink_metadata().is_err());
        assert!(external.join("keep").exists());
    }
}
