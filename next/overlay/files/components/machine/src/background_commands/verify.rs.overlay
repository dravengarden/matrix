//! Host-side pre-exec confinement verification gate (mirroring
//! `machine_browser/verify.rs`).
//!
//! Inspected strictly from outside the contained PID-1 init process BEFORE
//! sending the 1-byte `"G"` release token to `execve`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
use anyhow::Context as _;
#[cfg(any(test, target_os = "linux"))]
use anyhow::ensure;
use anyhow::{Result, bail};

#[derive(Debug, Clone)]
pub struct VerifyExpectations<'a> {
    pub pid: i32,
    pub expected_cgroup_suffix: Option<&'a str>,
    pub expected_cwd: &'a Path,
    /// Resolved host path requiring a separate state mask. None only when
    /// state is absent or already hidden by the verified private /tmp.
    pub state_dir: Option<&'a Path>,
    pub passthrough_paths: &'a [PathBuf],
    pub gate_slots_target: &'a Path,
    pub extra_ro_mounts: &'a [PathBuf],
    pub external_sockets: &'a [PathBuf],
    pub allowed_fds: BTreeSet<i32>,
    pub uid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    pub mount_id: u32,
    pub parent_id: u32,
    pub mount_point: String,
    pub mount_options: Vec<String>,
    pub fstype: String,
    pub super_options: Vec<String>,
}

impl MountEntry {
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.mount_options.iter().any(|opt| opt == "ro")
            || self.super_options.iter().any(|opt| opt == "ro")
    }
}

/// Parse Linux `/proc/<pid>/mountinfo`.
#[must_use]
pub fn parse_mountinfo(text: &str) -> Vec<MountEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let left_fields: Vec<&str> = left.split(' ').collect();
        let right_fields: Vec<&str> = right.split(' ').collect();
        if left_fields.len() < 6 || right_fields.len() < 3 {
            continue;
        }
        let Ok(mount_id) = left_fields[0].parse::<u32>() else {
            continue;
        };
        let Ok(parent_id) = left_fields[1].parse::<u32>() else {
            continue;
        };
        let mount_point = unescape_mountinfo(left_fields[4]);
        let mount_options = left_fields[5].split(',').map(str::to_owned).collect();
        let fstype = right_fields[0].to_owned();
        let super_options = right_fields[2].split(',').map(str::to_owned).collect();
        out.push(MountEntry {
            mount_id,
            parent_id,
            mount_point,
            mount_options,
            fstype,
            super_options,
        });
    }
    out
}

fn unescape_mountinfo(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..=i + 3]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            let val =
                ((bytes[i + 1] - b'0') << 6) | ((bytes[i + 2] - b'0') << 3) | (bytes[i + 3] - b'0');
            out.push(val);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Find the effective (most specific / last mounted) entry covering `path`.
#[cfg(any(test, target_os = "linux"))]
fn effective_mount<'a>(mounts: &'a [MountEntry], path: &str) -> Option<&'a MountEntry> {
    let norm = path.trim_end_matches('/');
    let norm = if norm.is_empty() { "/" } else { norm };
    let mut best: Option<(usize, &'a MountEntry)> = None;
    for entry in mounts {
        let mp = entry.mount_point.trim_end_matches('/');
        let mp = if mp.is_empty() { "/" } else { mp };
        let matches = mp == norm
            || mp == "/"
            || (norm.starts_with(mp) && norm.as_bytes().get(mp.len()) == Some(&b'/'));
        if matches {
            let depth = mp.len();
            if best.is_none_or(|(best_depth, _)| depth >= best_depth) {
                best = Some((depth, entry));
            }
        }
    }
    best.map(|(_, entry)| entry)
}

#[cfg(any(test, target_os = "linux"))]
fn check_ro_tmpfs_mask<'a>(mounts: &'a [MountEntry], path: &Path) -> Result<&'a MountEntry> {
    let path_str = path.to_string_lossy();
    let Some(entry) = effective_mount(mounts, &path_str) else {
        bail!("no mount entry covering masked path {}", path.display());
    };
    ensure!(
        entry.fstype == "tmpfs" && entry.is_read_only(),
        "masked path {} is covered by fstype={} ro={} instead of read-only tmpfs",
        path.display(),
        entry.fstype,
        entry.is_read_only()
    );
    Ok(entry)
}

/// Returns true iff `entry` descends from `ancestor_id` in the mountinfo tree.
/// Pre-existing host sub-mounts underneath an overmounted ro-tmpfs mask keep
/// their original underlying `parent_id` and are unreachable inside the
/// namespace, so they do NOT descend from the overmounting `mask_mount_id`.
#[cfg(any(test, target_os = "linux"))]
fn is_descendant_of(mounts: &[MountEntry], entry: &MountEntry, ancestor_id: u32) -> bool {
    let mut cur = entry;
    for _ in 0..=mounts.len() {
        if cur.parent_id == ancestor_id {
            return true;
        }
        if cur.parent_id == cur.mount_id {
            return false;
        }
        let Some(parent) = mounts.iter().find(|m| m.mount_id == cur.parent_id) else {
            return false;
        };
        cur = parent;
    }
    false
}

#[cfg(any(test, target_os = "linux"))]
fn validate_state_dir_submounts(
    child_mounts: &[MountEntry],
    state_dir: &Path,
    passthrough_paths: &[PathBuf],
) -> Result<()> {
    let state_mask = check_ro_tmpfs_mask(child_mounts, state_dir)?;
    let state_prefix = state_dir.to_string_lossy();
    let state_prefix = state_prefix.trim_end_matches('/');
    for entry in child_mounts {
        let mp = entry.mount_point.trim_end_matches('/');
        if mp != state_prefix
            && mp.starts_with(state_prefix)
            && mp.as_bytes().get(state_prefix.len()) == Some(&b'/')
            && is_descendant_of(child_mounts, entry, state_mask.mount_id)
        {
            let allowed = passthrough_paths.iter().any(|p| {
                let p_str = p.to_string_lossy();
                mp == p_str.trim_end_matches('/')
            });
            ensure!(
                allowed,
                "unexpected sub-mount {mp} inside masked state_dir {state_prefix}"
            );
        }
    }
    Ok(())
}

/// Perform full host-side confinement verification on `expect.pid`.
#[cfg(target_os = "linux")]
pub fn verify_pre_exec(expect: &VerifyExpectations<'_>) -> Result<()> {
    let pid = expect.pid;
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));

    // 1. All four namespaces must differ from host (`self`).
    for ns in ["user", "mnt", "cgroup", "pid"] {
        let own = std::fs::read_link(format!("/proc/self/ns/{ns}"))
            .with_context(|| format!("reading own ns/{ns}"))?;
        let child = std::fs::read_link(proc_dir.join("ns").join(ns))
            .with_context(|| format!("reading child ns/{ns}"))?;
        ensure!(own != child, "child shares host {ns} namespace ({child:?})");
    }

    // 2. Cgroup placement (when a delegated `task/` sub-cgroup is pinned).
    if let Some(suffix) = expect.expected_cgroup_suffix {
        let cgroup_text = std::fs::read_to_string(proc_dir.join("cgroup"))
            .context("reading child /proc/<pid>/cgroup")?;
        let in_expected = cgroup_text
            .lines()
            .any(|line| line.trim_end().ends_with(suffix));
        ensure!(
            in_expected,
            "child cgroup {cgroup_text:?} does not match expected {suffix:?}"
        );
    }

    // 3. NoNewPrivs: 1.
    let status = std::fs::read_to_string(proc_dir.join("status"))
        .context("reading child /proc/<pid>/status")?;
    let no_new_privs = status.lines().any(|line| {
        line.strip_prefix("NoNewPrivs:")
            .is_some_and(|val| val.trim() == "1")
    });
    ensure!(no_new_privs, "child does not have NoNewPrivs=1");

    // 4. Mount table verification.
    let host_mounts = parse_mountinfo(
        &std::fs::read_to_string("/proc/self/mountinfo").context("reading host mountinfo")?,
    );
    let child_mounts = parse_mountinfo(
        &std::fs::read_to_string(proc_dir.join("mountinfo")).context("reading child mountinfo")?,
    );

    // Fresh /proc mount.
    let host_proc = effective_mount(&host_mounts, "/proc")
        .ok_or_else(|| anyhow::anyhow!("host /proc mount missing"))?;
    let child_proc = effective_mount(&child_mounts, "/proc")
        .ok_or_else(|| anyhow::anyhow!("child /proc mount missing"))?;
    ensure!(
        child_proc.fstype == "proc" && child_proc.mount_id != host_proc.mount_id,
        "child /proc is not a fresh procfs mount"
    );

    // Private per-job /tmp distinct from host /tmp.
    let host_tmp = effective_mount(&host_mounts, "/tmp")
        .ok_or_else(|| anyhow::anyhow!("host /tmp mount missing"))?;
    let child_tmp = effective_mount(&child_mounts, "/tmp")
        .ok_or_else(|| anyhow::anyhow!("child /tmp mount missing"))?;
    ensure!(
        child_tmp.mount_point == "/tmp" && child_tmp.mount_id != host_tmp.mount_id,
        "child /tmp is not a private per-job mount"
    );

    // Shared rw /tmp/cowboy-gate-slots bind mount.
    let gate_str = expect.gate_slots_target.to_string_lossy();
    let gate_mount = effective_mount(&child_mounts, &gate_str)
        .ok_or_else(|| anyhow::anyhow!("missing gate-slots mount at {gate_str}"))?;
    ensure!(
        gate_mount.mount_point == gate_str.as_ref() && !gate_mount.is_read_only(),
        "gate-slots mount at {gate_str} must be read-write"
    );

    // Extra read-only directory mounts (e.g. `/tmp/cowboy-wf/{inputs,bridge,lease}`).
    for ro_target in expect.extra_ro_mounts {
        let ro_str = ro_target.to_string_lossy();
        let ro_mount = effective_mount(&child_mounts, &ro_str)
            .ok_or_else(|| anyhow::anyhow!("missing extra ro mount at {ro_str}"))?;
        ensure!(
            ro_mount.mount_point == ro_str.as_ref() && ro_mount.is_read_only(),
            "extra ro mount at {ro_str} must be mounted read-only"
        );
    }

    // Sensitive read-only tmpfs masks.
    check_ro_tmpfs_mask(&child_mounts, Path::new("/sys/fs/cgroup"))?;
    let run_user = PathBuf::from(format!("/run/user/{}", expect.uid));
    if run_user.exists() {
        check_ro_tmpfs_mask(&child_mounts, &run_user)?;
    }
    for runtime in super::init::RUNTIME_DIRECTORIES.map(Path::new) {
        if runtime.exists() {
            check_ro_tmpfs_mask(&child_mounts, runtime)?;
        }
    }
    if let Some(state_dir) = expect.state_dir {
        validate_state_dir_submounts(&child_mounts, state_dir, expect.passthrough_paths)?;
    }

    // External configured sockets outside already-masked directories must be read-only masked.
    for sock in expect.external_sockets {
        if !sock.try_exists()? {
            continue;
        }
        // Like the state mask, bind mounts over a configured socket path
        // traversing a symlink appear at its resolved path in mountinfo.
        let resolved = sock
            .canonicalize()
            .context("resolving external socket path")?;
        let s = resolved.to_string_lossy();
        let Some(entry) = effective_mount(&child_mounts, &s) else {
            bail!("no mount entry covering external socket {}", sock.display());
        };
        ensure!(
            entry.is_read_only(),
            "external socket {} is not read-only masked",
            sock.display()
        );
    }

    // 5. Post-mask cwd check.
    let child_cwd =
        std::fs::read_link(proc_dir.join("cwd")).context("reading child /proc/<pid>/cwd")?;
    ensure!(
        child_cwd == expect.expected_cwd,
        "child cwd {} != expected {}",
        child_cwd.display(),
        expect.expected_cwd.display()
    );

    // 6. Clean FD table: only expected stdio + sync/status pipe FDs.
    for entry in std::fs::read_dir(proc_dir.join("fd")).context("reading child /proc/<pid>/fd")? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Ok(fd) = name_str.parse::<i32>() else {
            continue;
        };
        ensure!(
            expect.allowed_fds.contains(&fd),
            "unexpected leaked file descriptor {fd} in contained child"
        );
    }

    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn verify_pre_exec(_expect: &VerifyExpectations<'_>) -> Result<()> {
    bail!("background command containment requires Linux")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn symlinked_state_dir_requires_canonical_mask_and_exact_passthroughs() {
        use super::super::init::StateMask;
        use std::fs;
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir_in("/var/tmp").unwrap();
        let state = root.path().canonicalize().unwrap().join("cowboy-machine");
        let alias = root.path().join("matrix-machine");
        let workspace = state.join("worktrees/sess-1");
        fs::create_dir_all(&workspace).unwrap();
        symlink(&state, &alias).unwrap();

        let mask = StateMask::resolve(&alias, &workspace, Some(&workspace))
            .unwrap()
            .unwrap();
        assert_eq!(mask.state_dir, state);
        assert_eq!(
            mask.passthroughs.as_slice(),
            std::slice::from_ref(&workspace)
        );

        // mount(2) records a mask on the real directory, not the symlink.
        let root_mount = "1 1 8:1 / / rw - ext4 /dev/example rw\n";
        let state_mount = format!("2 1 0:1 / {} ro - tmpfs none ro\n", state.display());
        let allowed = format!(
            "3 2 8:1 /wt {} rw - ext4 /dev/example rw\n",
            workspace.display()
        );
        let verify = |mountinfo: &str| {
            validate_state_dir_submounts(
                &parse_mountinfo(mountinfo),
                &mask.state_dir,
                &mask.passthroughs,
            )
        };
        assert!(verify(&format!("{root_mount}{state_mount}{allowed}")).is_ok());
        assert!(verify(root_mount).is_err());
        let alias_only = format!("2 1 0:1 / {} ro - tmpfs none ro\n", alias.display());
        assert!(verify(&format!("{root_mount}{alias_only}")).is_err());
        let writable = state_mount.replace(" ro", " rw");
        assert!(verify(&format!("{root_mount}{writable}{allowed}")).is_err());

        let unexpected = format!(
            "4 2 8:1 /data {}/private rw - ext4 /dev/example rw\n",
            state.display()
        );
        let err = verify(&format!("{root_mount}{state_mount}{allowed}{unexpected}")).unwrap_err();
        assert!(err.to_string().contains("unexpected sub-mount"));
    }

    #[test]
    fn shadowed_host_submount_under_state_dir_is_ignored_while_visible_submount_is_enforced() {
        let mountinfo = "\
303 1 259:9 /home /home rw,noatime - xfs /dev/nvme4n1 rw
1492 303 259:9 /dev/managed /home/draven/.local/state/cowboy-machine/execution/abc/managed rw,noatime - xfs /dev/nvme4n1 rw
1497 303 0:110 / /home/draven/.local/state/cowboy-machine ro,relatime - tmpfs none ro,size=4096k,mode=555
";
        let mounts = parse_mountinfo(mountinfo);
        let state_dir = Path::new("/home/draven/.local/state/cowboy-machine");
        validate_state_dir_submounts(&mounts, state_dir, &[])
            .expect("shadowed host sub-mount under overmounted ro tmpfs must be accepted");

        // An unauthorized sub-mount mounted ON TOP of the ro-tmpfs mask (parent_id=1497) must fail.
        let with_unauth = format!(
            "{mountinfo}1500 1497 259:9 /secret /home/draven/.local/state/cowboy-machine/secret rw - xfs /dev/nvme4n1 rw\n"
        );
        let err = validate_state_dir_submounts(&parse_mountinfo(&with_unauth), state_dir, &[])
            .expect_err("visible unauthorized sub-mount inside masked state_dir must fail");
        assert!(err.to_string().contains("unexpected sub-mount"));

        // An explicitly allowed passthrough sub-mount mounted on top of the ro-tmpfs mask must pass.
        let wt = PathBuf::from("/home/draven/.local/state/cowboy-machine/worktrees/sess-1");
        let with_passthrough = format!(
            "{mountinfo}1501 1497 259:9 /wt /home/draven/.local/state/cowboy-machine/worktrees/sess-1 rw - xfs /dev/nvme4n1 rw\n"
        );
        validate_state_dir_submounts(&parse_mountinfo(&with_passthrough), state_dir, &[wt])
            .expect("explicitly allowed passthrough sub-mount must pass");
    }
}
