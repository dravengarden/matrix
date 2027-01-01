//! Minimal audited `unsafe` syscall wrappers for Linux background-command
//! containment, PID-1 init supervision, and atomic `RENAME_NOREPLACE` claims.
//!
//! Every containment syscall runs inside the single-threaded `__bg-init` helper
//! process (before any Tokio runtime exists), so multi-threaded `fork` hazards
//! cannot occur.
#![allow(unsafe_code)]

#[cfg(target_os = "linux")]
use std::ffi::{CStr, CString};
use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::path::Path;

#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt as _;

#[cfg(target_os = "linux")]
pub enum Fork {
    Child,
    Parent(i32),
}

#[cfg(target_os = "linux")]
pub fn path_cstring(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL byte"))
}

/// Atomically rename `src` to `dst`, failing with `AlreadyExists` (`EEXIST`)
/// if `dst` already exists (`renameat2(..., RENAME_NOREPLACE)`).
#[cfg(target_os = "linux")]
pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    let src_c = path_cstring(src)?;
    let dst_c = path_cstring(dst)?;
    // SAFETY: both pointers are valid NUL-terminated C strings for the syscall.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            src_c.as_ptr(),
            libc::AT_FDCWD,
            dst_c.as_ptr(),
            libc::RENAME_NOREPLACE as libc::c_uint,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    // Fallback for filesystems that return ENOSYS/EINVAL for RENAME_NOREPLACE:
    // hard-link + unlink is atomic and fails with EEXIST if `dst` exists.
    if matches!(
        err.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
    ) {
        std::fs::hard_link(src, dst)?;
        let _ = std::fs::remove_file(src);
        return Ok(());
    }
    Err(err)
}

#[cfg(not(target_os = "linux"))]
pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    std::fs::hard_link(src, dst)?;
    let _ = std::fs::remove_file(src);
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn fork() -> io::Result<Fork> {
    // SAFETY: called only from the single-threaded `__bg-init` process.
    let pid = unsafe { libc::fork() };
    match pid {
        -1 => Err(io::Error::last_os_error()),
        0 => Ok(Fork::Child),
        pid => Ok(Fork::Parent(pid)),
    }
}

#[cfg(target_os = "linux")]
pub fn unshare_bg_namespaces() -> io::Result<()> {
    let flags =
        libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWCGROUP | libc::CLONE_NEWPID;
    // SAFETY: single-threaded helper; only namespace flags (no CLONE_FILES/FS/VM).
    let rc = unsafe { libc::unshare(flags) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn prctl_set_child_subreaper() -> io::Result<()> {
    // SAFETY: PR_SET_CHILD_SUBREAPER takes a scalar integer flag.
    let rc = unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn prctl_set_no_new_privs() -> io::Result<()> {
    // SAFETY: PR_SET_NO_NEW_PRIVS takes scalar arguments per prctl(2).
    let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn mount_private_root() -> io::Result<()> {
    let root = c"/";
    // SAFETY: valid static CStr pointer; null source/fstype/data for propagation change.
    let rc = unsafe {
        libc::mount(
            std::ptr::null(),
            root.as_ptr(),
            std::ptr::null(),
            libc::MS_REC | libc::MS_PRIVATE,
            std::ptr::null(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn mount_proc() -> io::Result<()> {
    let src = c"proc";
    let dst = c"/proc";
    let fstype = c"proc";
    // SAFETY: valid static CStr pointers.
    let rc = unsafe {
        libc::mount(
            src.as_ptr(),
            dst.as_ptr(),
            fstype.as_ptr(),
            libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
            std::ptr::null(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn mount_ro_tmpfs(target: &Path) -> io::Result<()> {
    let dst = path_cstring(target)?;
    let src = c"tmpfs";
    let fstype = c"tmpfs";
    let data = c"size=4k,mode=0555";
    let flags = libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    // SAFETY: valid NUL-terminated strings for mount(2).
    let rc = unsafe {
        libc::mount(
            src.as_ptr(),
            dst.as_ptr(),
            fstype.as_ptr(),
            flags,
            data.as_ptr().cast(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn mount_rw_tmpfs_small(target: &Path) -> io::Result<()> {
    let dst = path_cstring(target)?;
    let src = c"tmpfs";
    let fstype = c"tmpfs";
    let data = c"size=64k,mode=0755";
    let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    // SAFETY: valid NUL-terminated strings for mount(2).
    let rc = unsafe {
        libc::mount(
            src.as_ptr(),
            dst.as_ptr(),
            fstype.as_ptr(),
            flags,
            data.as_ptr().cast(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn mount_bind(source: &Path, target: &Path, recursive: bool) -> io::Result<()> {
    let src = path_cstring(source)?;
    let dst = path_cstring(target)?;
    let flags = if recursive {
        libc::MS_BIND | libc::MS_REC
    } else {
        libc::MS_BIND
    };
    // SAFETY: valid NUL-terminated strings for mount(2).
    let rc = unsafe {
        libc::mount(
            src.as_ptr(),
            dst.as_ptr(),
            std::ptr::null(),
            flags,
            std::ptr::null(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn remount_ro(target: &Path, bind: bool) -> io::Result<()> {
    let dst = path_cstring(target)?;
    let mut flags =
        libc::MS_REMOUNT | libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    if bind {
        flags |= libc::MS_BIND;
    }
    // SAFETY: valid NUL-terminated path for remount.
    let rc = unsafe {
        libc::mount(
            std::ptr::null(),
            dst.as_ptr(),
            std::ptr::null(),
            flags,
            std::ptr::null(),
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn open_opath_dir(path: &Path) -> io::Result<OwnedFd> {
    let c = path_cstring(path)?;
    // SAFETY: valid CString path; wraps returned owned fd on success.
    let fd = unsafe {
        libc::open(
            c.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "linux")]
pub fn pipe_cloexec() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: valid 2-element array for pipe2(2).
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

#[cfg(target_os = "linux")]
pub fn clear_cloexec(fd: RawFd) -> io::Result<()> {
    // SAFETY: scalar fcntl flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Close every open file descriptor >= 3 not listed in `keep`.
#[cfg(target_os = "linux")]
pub fn close_fds_except(keep: &[RawFd]) -> io::Result<()> {
    let mut to_close = Vec::new();
    for entry in std::fs::read_dir("/proc/self/fd")? {
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(fd) = name.parse::<RawFd>() else {
            continue;
        };
        if fd >= 3 && !keep.contains(&fd) {
            to_close.push(fd);
        }
    }
    for fd in to_close {
        // SAFETY: closing descriptors owned by this single-threaded child process.
        let _ = unsafe { libc::close(fd) };
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn sigset(signals: &[i32]) -> libc::sigset_t {
    let mut set = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: initializing sigset_t with sigemptyset/sigaddset.
    unsafe {
        libc::sigemptyset(set.as_mut_ptr());
        for &sig in signals {
            libc::sigaddset(set.as_mut_ptr(), sig);
        }
        set.assume_init()
    }
}

#[cfg(target_os = "linux")]
pub fn block_signals(signals: &[i32]) -> io::Result<()> {
    let set = sigset(signals);
    // SAFETY: initialized sigset_t; null oldset permitted.
    let rc = unsafe { libc::sigprocmask(libc::SIG_BLOCK, &raw const set, std::ptr::null_mut()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn unblock_all_signals() -> io::Result<()> {
    let set = sigset(&[]);
    // SAFETY: initialized empty sigset_t; null oldset permitted.
    let rc = unsafe { libc::sigprocmask(libc::SIG_SETMASK, &raw const set, std::ptr::null_mut()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn signalfd_create(signals: &[i32]) -> io::Result<OwnedFd> {
    let set = sigset(signals);
    // SAFETY: initialized sigset_t; wraps fresh owned fd.
    let fd = unsafe { libc::signalfd(-1, &raw const set, libc::SFD_CLOEXEC) };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

#[cfg(target_os = "linux")]
pub fn read_signalfd(fd: &OwnedFd) -> io::Result<u32> {
    let mut info = std::mem::MaybeUninit::<libc::signalfd_siginfo>::zeroed();
    let size = std::mem::size_of::<libc::signalfd_siginfo>();
    loop {
        // SAFETY: reading exactly sizeof(signalfd_siginfo) bytes into aligned buffer.
        let n = unsafe { libc::read(fd.as_raw_fd(), info.as_mut_ptr().cast(), size) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return Err(err);
        }
        if usize::try_from(n).ok() != Some(size) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short signalfd read",
            ));
        }
        let info = unsafe { info.assume_init() };
        return Ok(info.ssi_signo);
    }
}

#[cfg(target_os = "linux")]
pub fn setpgid_self() -> io::Result<()> {
    // SAFETY: setpgid(0, 0) puts the calling child in its own process group.
    let rc = unsafe { libc::setpgid(0, 0) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub fn kill_process_group(pgid: i32, sig: i32) {
    if pgid > 0 {
        // SAFETY: sending a signal to child process group `-pgid`.
        let _ = unsafe { libc::kill(-pgid, sig) };
    }
}

#[cfg(target_os = "linux")]
pub fn waitpid_any_nonblocking() -> io::Result<Option<(i32, i32)>> {
    let mut status: libc::c_int = 0;
    // SAFETY: valid pointer to stack c_int.
    let pid = unsafe { libc::waitpid(-1, &raw mut status, libc::WNOHANG) };
    if pid > 0 {
        Ok(Some((pid, status)))
    } else if pid == 0 {
        Ok(None)
    } else {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ECHILD) {
            Ok(None)
        } else {
            Err(err)
        }
    }
}

#[cfg(target_os = "linux")]
pub fn waitpid_blocking(pid: i32) -> io::Result<i32> {
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: valid pointer to stack c_int.
        let rc = unsafe { libc::waitpid(pid, &raw mut status, 0) };
        if rc == pid {
            return Ok(status);
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return Err(err);
    }
}

#[cfg(target_os = "linux")]
pub fn execve(path: &CStr, argv: &[CString], envp: &[CString]) -> io::Error {
    let mut argv_ptrs: Vec<*const libc::c_char> = argv.iter().map(|s| s.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let mut envp_ptrs: Vec<*const libc::c_char> = envp.iter().map(|s| s.as_ptr()).collect();
    envp_ptrs.push(std::ptr::null());
    // SAFETY: all pointers reference live CStrings and both arrays are NULL-terminated.
    unsafe { libc::execve(path.as_ptr(), argv_ptrs.as_ptr(), envp_ptrs.as_ptr()) };
    io::Error::last_os_error()
}

/// The user namespace that owns the namespace `fd` refers to (`ioctl_ns(2)`).
#[cfg(target_os = "linux")]
pub fn owning_user_namespace(fd: std::os::fd::BorrowedFd<'_>) -> io::Result<OwnedFd> {
    const NS_GET_USERNS: libc::Ioctl = 0xb701;
    // SAFETY: the request takes no argument and returns a new descriptor.
    let owner = unsafe { libc::ioctl(fd.as_raw_fd(), NS_GET_USERNS) };
    if owner < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the kernel just returned this descriptor, which nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(owner) })
}

#[cfg(target_os = "linux")]
pub fn exit_immediate(code: i32) -> ! {
    // SAFETY: `_exit` terminates the child process immediately without running
    // parent atexit handlers.
    unsafe { libc::_exit(code) }
}
