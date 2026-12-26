// Derived from the first-party Blitz supervisor; Apache-2.0 (see LICENSE-APACHE).
//! The seccomp-BPF program every sandboxed process runs under.
//!
//! bubblewrap installs it (`--seccomp FD`) after its own namespace setup and
//! immediately before `exec`, with `no_new_privs` set, so the filter covers
//! the whole sandboxed process tree but not bubblewrap's setup.
//!
//! Policy: default allow, with a fixed denylist of kernel attack surface a
//! read program never needs (modeled on the Flatpak and container defaults).
//! The sandbox already runs with every namespace unshared, all capabilities
//! dropped and no network; the filter narrows the syscall surface that remains
//! reachable from inside it.
//!
//! - a foreign syscall ABI (another `AUDIT_ARCH`, or x32 on x86-64) kills the
//!   process;
//! - denied syscalls fail with `EPERM`;
//! - `clone` creating any namespace fails with `EPERM`; `clone3`, whose flags
//!   live in user memory the filter cannot inspect, fails with `ENOSYS` so libc
//!   falls back to `clone`;
//! - `socket` and `socketpair` outside `AF_UNIX` fail with `EAFNOSUPPORT`;
//! - native AIO (`io_setup`) fails with `ENOSYS`, so the host-wide
//!   `aio-max-nr` pool cannot be drained;
//! - `ioctl` `TIOCSTI` and `TIOCLINUX` (terminal injection) fail with `EPERM`;
//! - `personality` other than a query fails with `EPERM`.

/// The argv placeholder the trusted launcher replaces with the descriptor
/// number of a memfd holding [`program`].
pub const FD_PLACEHOLDER: &str = "@blitz-seccomp-fd@";

const LD_W_ABS: u16 = 0x20;
const JEQ_K: u16 = 0x15;
const JGE_K: u16 = 0x35;
const JSET_K: u16 = 0x45;
const RET_K: u16 = 0x06;

const RET_ALLOW: u32 = 0x7fff_0000;
const RET_KILL_PROCESS: u32 = 0x8000_0000;
const RET_ERRNO: u32 = 0x0005_0000;

const OFF_NR: u32 = 0;
const OFF_ARCH: u32 = 4;
/// Low 32 bits of argument `i` (little-endian `seccomp_data`).
const fn arg_lo(i: u32) -> u32 {
    16 + 8 * i
}

const EPERM: u32 = 1;
const ENOSYS: u32 = 38;
const EAFNOSUPPORT: u32 = 97;

const CLONE_NEW_ANY: u32 = 0x0000_0080 // CLONE_NEWTIME
    | 0x0002_0000 // CLONE_NEWNS
    | 0x0200_0000 // CLONE_NEWCGROUP
    | 0x0400_0000 // CLONE_NEWUTS
    | 0x0800_0000 // CLONE_NEWIPC
    | 0x1000_0000 // CLONE_NEWUSER
    | 0x2000_0000 // CLONE_NEWPID
    | 0x4000_0000; // CLONE_NEWNET

/// Only `AF_UNIX`: the tools talk to the broker over Unix sockets and the
/// network namespace is empty, so no inet or netlink socket is needed.
const AF_UNIX: u32 = 1;
const TIOCSTI: u32 = 0x5412;
const TIOCLINUX: u32 = 0x541c;
const PER_QUERY: u32 = 0xffff_ffff;

#[cfg(all(
    all(
        target_os = "linux",
        target_endian = "little",
        target_pointer_width = "64",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    target_arch = "x86_64"
))]
mod arch {
    pub const AUDIT_ARCH: u32 = 0xc000_003e;
    /// x32 syscalls set this bit; they are a separate ABI.
    pub const X32_BIT: Option<u32> = Some(0x4000_0000);
    pub use libc::{
        SYS_acct, SYS_add_key, SYS_adjtimex, SYS_bpf, SYS_chroot, SYS_clock_adjtime,
        SYS_clock_settime, SYS_clone, SYS_clone3, SYS_delete_module, SYS_fanotify_init,
        SYS_finit_module, SYS_fsconfig, SYS_fsmount, SYS_fsopen, SYS_fspick, SYS_init_module,
        SYS_io_setup, SYS_io_uring_enter, SYS_io_uring_register, SYS_io_uring_setup, SYS_ioctl,
        SYS_ioperm, SYS_iopl, SYS_kcmp, SYS_kexec_file_load, SYS_kexec_load, SYS_keyctl,
        SYS_lookup_dcookie, SYS_mount, SYS_mount_setattr, SYS_move_mount, SYS_name_to_handle_at,
        SYS_open_by_handle_at, SYS_open_tree, SYS_perf_event_open, SYS_personality,
        SYS_pidfd_getfd, SYS_pivot_root, SYS_process_vm_readv, SYS_process_vm_writev, SYS_ptrace,
        SYS_quotactl, SYS_reboot, SYS_request_key, SYS_setdomainname, SYS_sethostname, SYS_setns,
        SYS_settimeofday, SYS_socket, SYS_socketpair, SYS_swapoff, SYS_swapon, SYS_syslog,
        SYS_umount2, SYS_unshare, SYS_uselib, SYS_userfaultfd, SYS_vhangup,
    };
    pub const ARCH_ONLY: &[libc::c_long] = &[SYS_ioperm, SYS_iopl, SYS_uselib];
}

#[cfg(all(
    all(
        target_os = "linux",
        target_endian = "little",
        target_pointer_width = "64",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    target_arch = "aarch64"
))]
mod arch {
    pub const AUDIT_ARCH: u32 = 0xc000_00b7;
    pub const X32_BIT: Option<u32> = None;
    pub use libc::{
        SYS_acct, SYS_add_key, SYS_adjtimex, SYS_bpf, SYS_chroot, SYS_clock_adjtime,
        SYS_clock_settime, SYS_clone, SYS_clone3, SYS_delete_module, SYS_fanotify_init,
        SYS_finit_module, SYS_fsconfig, SYS_fsmount, SYS_fsopen, SYS_fspick, SYS_init_module,
        SYS_io_setup, SYS_io_uring_enter, SYS_io_uring_register, SYS_io_uring_setup, SYS_ioctl,
        SYS_kcmp, SYS_kexec_file_load, SYS_kexec_load, SYS_keyctl, SYS_lookup_dcookie, SYS_mount,
        SYS_mount_setattr, SYS_move_mount, SYS_name_to_handle_at, SYS_open_by_handle_at,
        SYS_open_tree, SYS_perf_event_open, SYS_personality, SYS_pidfd_getfd, SYS_pivot_root,
        SYS_process_vm_readv, SYS_process_vm_writev, SYS_ptrace, SYS_quotactl, SYS_reboot,
        SYS_request_key, SYS_setdomainname, SYS_sethostname, SYS_setns, SYS_settimeofday,
        SYS_socket, SYS_socketpair, SYS_swapoff, SYS_swapon, SYS_syslog, SYS_umount2, SYS_unshare,
        SYS_userfaultfd, SYS_vhangup,
    };
    pub const ARCH_ONLY: &[libc::c_long] = &[];
}

#[derive(Clone, Copy)]
struct Insn {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

const fn stmt(code: u16, k: u32) -> Insn {
    Insn {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

const fn jump(code: u16, k: u32, jt: u8, jf: u8) -> Insn {
    Insn { code, jt, jf, k }
}

#[cfg(all(
    target_os = "linux",
    target_endian = "little",
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn denied() -> Vec<u32> {
    use arch::*;
    let mut v: Vec<libc::c_long> = vec![
        SYS_acct,
        SYS_add_key,
        SYS_adjtimex,
        SYS_bpf,
        SYS_chroot,
        SYS_clock_adjtime,
        SYS_clock_settime,
        SYS_delete_module,
        SYS_fanotify_init,
        SYS_finit_module,
        SYS_fsconfig,
        SYS_fsmount,
        SYS_fsopen,
        SYS_fspick,
        SYS_init_module,
        SYS_io_uring_enter,
        SYS_io_uring_register,
        SYS_io_uring_setup,
        SYS_kcmp,
        SYS_kexec_file_load,
        SYS_kexec_load,
        SYS_keyctl,
        SYS_lookup_dcookie,
        SYS_mount,
        SYS_mount_setattr,
        SYS_move_mount,
        SYS_name_to_handle_at,
        SYS_open_by_handle_at,
        SYS_open_tree,
        SYS_perf_event_open,
        SYS_pidfd_getfd,
        SYS_pivot_root,
        SYS_process_vm_readv,
        SYS_process_vm_writev,
        SYS_ptrace,
        SYS_quotactl,
        SYS_reboot,
        SYS_request_key,
        SYS_setdomainname,
        SYS_sethostname,
        SYS_setns,
        SYS_settimeofday,
        SYS_swapoff,
        SYS_swapon,
        SYS_syslog,
        SYS_umount2,
        SYS_unshare,
        SYS_userfaultfd,
        SYS_vhangup,
    ];
    v.extend_from_slice(ARCH_ONLY);
    v.into_iter().map(|n| n as u32).collect()
}

/// The filter as `struct sock_filter[]` bytes in native byte order, or `None`
/// on an architecture without a filter.
pub fn program() -> Option<Vec<u8>> {
    #[cfg(all(
        target_os = "linux",
        target_endian = "little",
        target_pointer_width = "64",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        use arch::*;
        let mut p = vec![
            stmt(LD_W_ABS, OFF_ARCH),
            jump(JEQ_K, AUDIT_ARCH, 1, 0),
            stmt(RET_K, RET_KILL_PROCESS),
            stmt(LD_W_ABS, OFF_NR),
        ];
        if let Some(bit) = X32_BIT {
            p.push(jump(JGE_K, bit, 0, 1));
            p.push(stmt(RET_K, RET_KILL_PROCESS));
        }
        for nr in denied() {
            p.push(jump(JEQ_K, nr, 0, 1));
            p.push(stmt(RET_K, RET_ERRNO | EPERM));
        }
        p.push(jump(JEQ_K, SYS_clone3 as u32, 0, 1));
        p.push(stmt(RET_K, RET_ERRNO | ENOSYS));

        p.push(jump(JEQ_K, SYS_clone as u32, 0, 4));
        p.push(stmt(LD_W_ABS, arg_lo(0)));
        p.push(jump(JSET_K, CLONE_NEW_ANY, 0, 1));
        p.push(stmt(RET_K, RET_ERRNO | EPERM));
        p.push(stmt(RET_K, RET_ALLOW));

        for nr in [SYS_socket, SYS_socketpair] {
            p.push(jump(JEQ_K, nr as u32, 0, 4));
            p.push(stmt(LD_W_ABS, arg_lo(0)));
            p.push(jump(JEQ_K, AF_UNIX, 1, 0));
            p.push(stmt(RET_K, RET_ERRNO | EAFNOSUPPORT));
            p.push(stmt(RET_K, RET_ALLOW));
        }

        p.push(jump(JEQ_K, SYS_io_setup as u32, 0, 1));
        p.push(stmt(RET_K, RET_ERRNO | ENOSYS));

        p.push(jump(JEQ_K, SYS_ioctl as u32, 0, 5));
        p.push(stmt(LD_W_ABS, arg_lo(1)));
        p.push(jump(JEQ_K, TIOCSTI, 2, 0));
        p.push(jump(JEQ_K, TIOCLINUX, 1, 0));
        p.push(stmt(RET_K, RET_ALLOW));
        p.push(stmt(RET_K, RET_ERRNO | EPERM));

        p.push(jump(JEQ_K, SYS_personality as u32, 0, 4));
        p.push(stmt(LD_W_ABS, arg_lo(0)));
        p.push(jump(JEQ_K, PER_QUERY, 1, 0));
        p.push(stmt(RET_K, RET_ERRNO | EPERM));
        p.push(stmt(RET_K, RET_ALLOW));

        p.push(stmt(RET_K, RET_ALLOW));

        let mut out = Vec::with_capacity(p.len() * 8);
        for i in p {
            out.extend_from_slice(&i.code.to_ne_bytes());
            out.push(i.jt);
            out.push(i.jf);
            out.extend_from_slice(&i.k.to_ne_bytes());
        }
        Some(out)
    }
    #[cfg(not(all(
        target_os = "linux",
        target_endian = "little",
        target_pointer_width = "64",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    {
        None
    }
}

/// The number of seccomp filters `/proc/<pid>/status` text reports in force,
/// or `None` unless the process is in filter mode (`Seccomp: 2`) or the
/// text has no well-formed count. Filters are inherited and stack, so the
/// sandbox's own filter is identified by the count rising by exactly one
/// over the launching side's.
pub fn filter_count(status: &str) -> Option<u32> {
    let field = |name: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .map(str::trim)
    };
    let count = field("Seccomp_filters:")?.parse::<u32>().ok()?;
    match field("Seccomp:")? {
        "2" => Some(count),
        "0" if count == 0 => Some(0),
        _ => None,
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;

    #[test]
    fn program_is_well_formed() {
        let Some(bytes) = program() else { return };
        assert_eq!(bytes.len() % 8, 0);
        let n = bytes.len() / 8;
        assert!(n < 4096, "BPF_MAXINSNS");
        for (idx, c) in bytes.chunks(8).enumerate() {
            let code = u16::from_ne_bytes([c[0], c[1]]);
            let (jt, jf) = (c[2] as usize, c[3] as usize);
            if code & 0x07 == 0x05 {
                assert!(idx + 1 + jt.max(jf) < n, "jump out of range at {idx}");
            }
        }
        // The last instruction is a return.
        let last = &bytes[bytes.len() - 8..];
        assert_eq!(u16::from_ne_bytes([last[0], last[1]]), RET_K);
    }

    #[test]
    fn status_parsing() {
        assert_eq!(
            filter_count("Name:\tx\nSeccomp:\t2\nSeccomp_filters:\t3\n"),
            Some(3)
        );
        assert_eq!(filter_count("Seccomp:\t0\nSeccomp_filters:\t0\n"), Some(0));
        assert_eq!(filter_count("Seccomp:\t2\n"), None);
        assert_eq!(filter_count("Seccomp:\t1\nSeccomp_filters:\t0\n"), None);
    }

    /// Install the filter in a forked child and observe its effect on real
    /// syscalls; the child reports a bitmask of failed expectations.
    #[cfg(all(
        target_os = "linux",
        target_endian = "little",
        target_pointer_width = "64",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn filter_denies_and_allows() {
        let bytes = program().unwrap();
        let prog = libc::sock_fprog {
            len: (bytes.len() / 8) as u16,
            filter: bytes.as_ptr() as *mut libc::sock_filter,
        };
        // SAFETY: the child only issues raw syscalls before `_exit`.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                let errno = || *libc::__errno_location();
                let mut fail: i32 = 0;
                // A service with `LockPersonality=` may not even ask.
                let query = || libc::syscall(libc::SYS_personality, 0xffff_ffffu32 as libc::c_long);
                let may_query = query() >= 0;
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                    || libc::prctl(
                        libc::PR_SET_SECCOMP,
                        libc::SECCOMP_MODE_FILTER,
                        &prog as *const _ as libc::c_ulong,
                    ) != 0
                {
                    libc::_exit(100);
                }
                let mut expect = |bit: i32, r: libc::c_long, want: i32| {
                    if !(r == -1 && errno() == want) {
                        fail |= 1 << bit;
                    }
                };
                expect(0, libc::syscall(libc::SYS_ptrace, 0, 0, 0, 0), libc::EPERM);
                expect(
                    1,
                    libc::syscall(libc::SYS_unshare, libc::CLONE_NEWUSER),
                    libc::EPERM,
                );
                expect(2, libc::syscall(libc::SYS_clone3, 0, 0), libc::ENOSYS);
                expect(
                    3,
                    libc::syscall(libc::SYS_socket, libc::AF_PACKET, libc::SOCK_RAW, 0),
                    libc::EAFNOSUPPORT,
                );
                expect(
                    4,
                    libc::syscall(libc::SYS_clone, libc::CLONE_NEWUSER, 0, 0, 0, 0),
                    libc::EPERM,
                );
                expect(
                    5,
                    libc::syscall(libc::SYS_personality, 0x0040000),
                    libc::EPERM,
                );
                expect(
                    6,
                    libc::syscall(libc::SYS_io_uring_setup, 1, 0),
                    libc::EPERM,
                );
                expect(
                    7,
                    libc::syscall(libc::SYS_ioctl, 0, libc::TIOCSTI, 0),
                    libc::EPERM,
                );
                expect(
                    8,
                    libc::syscall(libc::SYS_socket, libc::AF_INET, libc::SOCK_STREAM, 0),
                    libc::EAFNOSUPPORT,
                );
                let mut pair = [0 as libc::c_int; 2];
                expect(
                    9,
                    libc::syscall(
                        libc::SYS_socketpair,
                        libc::AF_INET,
                        libc::SOCK_STREAM,
                        0,
                        pair.as_mut_ptr(),
                    ),
                    libc::EAFNOSUPPORT,
                );
                expect(10, libc::syscall(libc::SYS_io_setup, 1, 0), libc::ENOSYS);
                // Allowed paths still work.
                let s = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                if s < 0 {
                    fail |= 1 << 11;
                } else {
                    libc::close(s);
                }
                if may_query && query() < 0 {
                    fail |= 1 << 12;
                }
                if libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, pair.as_mut_ptr()) != 0 {
                    fail |= 1 << 14;
                }
                if libc::getpid() <= 0 {
                    fail |= 1 << 13;
                }
                // Exit code: 0, or 1 + the index of the first failed expectation.
                libc::_exit(if fail == 0 {
                    0
                } else {
                    1 + fail.trailing_zeros() as i32
                });
            }
        }
        let mut status = 0;
        loop {
            let r = unsafe { libc::waitpid(pid, &mut status, 0) };
            if r == pid {
                break;
            }
            let interrupted = std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR);
            assert!(r == -1 && interrupted, "waitpid failed");
        }
        assert!(libc::WIFEXITED(status), "child status {status:#x}");
        assert_eq!(libc::WEXITSTATUS(status), 0, "1 + first failed expectation");
    }
}
