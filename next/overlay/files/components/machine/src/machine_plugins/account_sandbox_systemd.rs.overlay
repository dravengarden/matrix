//! Bounded fail-closed Linux systemd + cgroup v2 verification for both
//! retired system-level `cga-<key>-*` / `cowboy-accounts-<key>.slice` units
//! and direct user-level `cowboy-auth-*` / `cowboy-usage-*` transient units.
use super::*;

#[cfg(target_os = "linux")]
const SYSTEMCTL_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(target_os = "linux")]
const LEGACY_SLICE_PREFIX: &str = "cowboy-accounts-";
#[cfg(target_os = "linux")]
const LEGACY_ROOT_SLICE: &str = "cowboy.slice";
#[cfg(target_os = "linux")]
const LEGACY_PARENT_SLICE: &str = "cowboy-accounts.slice";
#[cfg(target_os = "linux")]
pub(crate) const DIRECT_USER_UNIT_SLICE: &str = "app.slice";
#[cfg(target_os = "linux")]
const LEGACY_DAEMON_SOCKET: &str = "cowboy-account-sandbox.socket";
#[cfg(target_os = "linux")]
const LEGACY_DAEMON_SERVICE: &str = "cowboy-account-sandbox.service";

#[cfg(target_os = "linux")]
pub(super) fn is_cga_unit(unit: &str) -> bool {
    let Some(rest) = unit.strip_prefix(LEGACY_USER_PREFIX) else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".service") else {
        return false;
    };
    let Some((key, suffix)) = rest.split_once('-') else {
        return false;
    };
    key.len() == LEGACY_KEY_LEN
        && key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && !suffix.is_empty()
}

#[cfg(target_os = "linux")]
fn parse_systemctl_fields(text: &str) -> Result<BTreeMap<&str, &str>> {
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line
            .split_once('=')
            .context("invalid systemctl show property line")?;
        ensure!(
            fields.insert(key, value).is_none(),
            "duplicate systemctl property {key}"
        );
    }
    Ok(fields)
}

#[cfg(target_os = "linux")]
pub(super) fn run_systemctl_bounded(
    env: &LegacySandboxEnv,
    args: &[&str],
) -> Result<std::process::Output> {
    #[cfg(test)]
    if let Some(hook) = &env.systemctl {
        let output = hook(args)?;
        ensure!(
            output.status.success(),
            "systemctl {} failed with status {}",
            args.join(" "),
            output.status
        );
        return Ok(output);
    }
    #[cfg(not(test))]
    let _ = env;
    let mut child = std::process::Command::new("systemctl")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawning systemctl {}", args.join(" ")))?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + SYSTEMCTL_TIMEOUT;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                bail!("systemctl {} timed out", args.join(" "));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    ensure!(
        status.success(),
        "systemctl {} failed ({}): {}",
        args.join(" "),
        status,
        String::from_utf8_lossy(&stderr).trim()
    );
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(target_os = "linux")]
fn cgroup_root(env: &LegacySandboxEnv) -> &Path {
    #[cfg(test)]
    if let Some(root) = env.cgroup_root.as_deref() {
        return root;
    }
    #[cfg(not(test))]
    let _ = env;
    Path::new("/sys/fs/cgroup")
}

#[cfg(target_os = "linux")]
fn ensure_cgroup_v2_available(env: &LegacySandboxEnv) -> Result<&Path> {
    let base = cgroup_root(env);
    ensure!(
        base.join("cgroup.controllers").is_file(),
        "cgroup v2 hierarchy unavailable at {}",
        base.display()
    );
    Ok(base)
}

#[cfg(target_os = "linux")]
fn verify_cgroup_dir_empty_recursive(dir: &Path, depth: usize) -> Result<()> {
    ensure!(depth < 32, "cgroup nesting depth exceeded");
    match fs::symlink_metadata(dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        result => ensure!(
            result?.is_dir(),
            "invalid cgroup directory {}",
            dir.display()
        ),
    }
    let events = fs::read_to_string(dir.join("cgroup.events"))
        .with_context(|| format!("reading {}/cgroup.events", dir.display()))?;
    let populations: Vec<&str> = events
        .lines()
        .filter_map(|line| line.strip_prefix("populated "))
        .collect();
    ensure!(
        populations == ["0"],
        "cgroup {} is still populated",
        dir.display()
    );
    let procs = fs::read_to_string(dir.join("cgroup.procs"))
        .with_context(|| format!("reading {}/cgroup.procs", dir.display()))?;
    ensure!(
        procs.trim().is_empty(),
        "cgroup {} still contains live processes",
        dir.display()
    );
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            verify_cgroup_dir_empty_recursive(&entry.path(), depth + 1)?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn verify_cgroup_empty(env: &LegacySandboxEnv, cgroup: &str, require_v2: bool) -> Result<()> {
    let base = if require_v2 {
        ensure_cgroup_v2_available(env)?
    } else {
        cgroup_root(env)
    };
    if cgroup.is_empty() {
        return Ok(());
    }
    let rel = Path::new(cgroup);
    ensure!(
        rel.is_absolute()
            && rel
                .components()
                .skip(1)
                .all(|part| matches!(part, std::path::Component::Normal(_))),
        "invalid unit cgroup path {cgroup}"
    );
    let dir = base.join(rel.strip_prefix("/")?);
    verify_cgroup_dir_empty_recursive(&dir, 0)
}

/// Resolve the deterministic cgroup v2 path for a transient user unit placed
/// under `app.slice` (`<app.slice ControlGroup>/<unit>`). Fails closed if
/// cgroup v2 or `app.slice` cannot be queried (R3-H8).
pub(super) fn expected_user_unit_cgroup_blocking(
    env: &LegacySandboxEnv,
    unit: &str,
) -> Result<Option<String>> {
    #[cfg(target_os = "linux")]
    {
        ensure!(
            (unit.starts_with("cowboy-auth-") || unit.starts_with("cowboy-usage-"))
                && unit.ends_with(".service"),
            "unexpected transient user unit {unit}"
        );
        let _ = ensure_cgroup_v2_available(env)?;
        let show = run_systemctl_bounded(
            env,
            &[
                "--user",
                "show",
                "--property=Id,LoadState,ControlGroup",
                DIRECT_USER_UNIT_SLICE,
            ],
        )?;
        let text = String::from_utf8(show.stdout).context("invalid systemctl show output")?;
        let fields = parse_systemctl_fields(&text)?;
        ensure!(
            fields.get("Id") == Some(&DIRECT_USER_UNIT_SLICE)
                && fields.get("LoadState") == Some(&"loaded"),
            "user slice {DIRECT_USER_UNIT_SLICE} unavailable"
        );
        let slice_cgroup = *fields
            .get("ControlGroup")
            .context("missing user slice ControlGroup")?;
        ensure!(
            !slice_cgroup.is_empty() && slice_cgroup.starts_with('/'),
            "empty user slice ControlGroup for {DIRECT_USER_UNIT_SLICE}"
        );
        let full = format!("{}/{unit}", slice_cgroup.trim_end_matches('/'));
        let rel = Path::new(&full);
        ensure!(
            rel.is_absolute()
                && rel
                    .components()
                    .skip(1)
                    .all(|part| matches!(part, std::path::Component::Normal(_))),
            "invalid expected unit cgroup path {full}"
        );
        Ok(Some(full))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (env, unit);
        Ok(None)
    }
}

/// Confirm one systemd unit (system or `--user`) is inactive/failed with no
/// queued job, empty `list-jobs`, and empty recursive cgroup. Returns the
/// unit's `InvocationID` when present so callers can bracket daemonless checks.
#[cfg(target_os = "linux")]
fn confirm_systemd_unit_inactive(
    env: &LegacySandboxEnv,
    unit: &str,
    user_bus: bool,
    require_v2: bool,
) -> Result<String> {
    let show_args: Vec<&str> = if user_bus {
        vec![
            "--user",
            "show",
            "--property=Id,LoadState,ActiveState,Job,ControlGroup,InvocationID",
            "--",
            unit,
        ]
    } else {
        vec![
            "show",
            "--property=Id,LoadState,ActiveState,Job,ControlGroup,InvocationID",
            "--",
            unit,
        ]
    };
    let show = run_systemctl_bounded(env, &show_args)?;
    let text = String::from_utf8(show.stdout).context("invalid systemctl show output")?;
    let fields = parse_systemctl_fields(&text)?;
    ensure!(
        fields.get("Id") == Some(&unit),
        "unit query identity mismatch for {unit}"
    );
    let load_state = *fields.get("LoadState").context("missing LoadState")?;
    ensure!(
        matches!(load_state, "loaded" | "not-found"),
        "unit {unit} has unknown LoadState {load_state}"
    );
    let active_state = *fields.get("ActiveState").context("missing ActiveState")?;
    ensure!(
        matches!(active_state, "inactive" | "failed"),
        "unit {unit} is still {active_state}"
    );
    let job = *fields.get("Job").context("missing Job")?;
    ensure!(job.is_empty(), "unit {unit} has queued job {job}");
    let cgroup = *fields.get("ControlGroup").context("missing ControlGroup")?;
    verify_cgroup_empty(env, cgroup, require_v2)?;
    let invocation = fields
        .get("InvocationID")
        .copied()
        .unwrap_or_default()
        .to_owned();

    let jobs_args: Vec<&str> = if user_bus {
        vec!["--user", "list-jobs", "--no-legend", "--plain", "--", unit]
    } else {
        vec!["list-jobs", "--no-legend", "--plain", "--", unit]
    };
    let jobs = run_systemctl_bounded(env, &jobs_args)?;
    let jobs_text = String::from_utf8(jobs.stdout).context("invalid systemctl list-jobs output")?;
    ensure!(
        jobs_text.trim().is_empty(),
        "unit {unit} has pending systemd jobs"
    );
    Ok(invocation)
}

/// Verify the retired account-sandbox socket and service are settled so no
/// running daemon can submit a new `cga-*` unit across the listing window;
/// returns the daemon service's `InvocationID` for bracketing.
#[cfg(target_os = "linux")]
fn confirm_legacy_daemon_settled(env: &LegacySandboxEnv) -> Result<String> {
    let _ = confirm_systemd_unit_inactive(env, LEGACY_DAEMON_SOCKET, false, true)?;
    confirm_systemd_unit_inactive(env, LEGACY_DAEMON_SERVICE, false, true)
}

/// A retired systemd slice can stay active without any active child units
/// or processes. Prove its emptiness rather than requiring it to be stopped.
#[cfg(target_os = "linux")]
fn confirm_legacy_slice_empty(env: &LegacySandboxEnv, base: &Path, slice: &str) -> Result<()> {
    let show = run_systemctl_bounded(
        env,
        &[
            "show",
            "--property=Id,LoadState,ActiveState,SubState,Job,ControlGroup,TasksCurrent,SliceOf",
            "--",
            slice,
        ],
    )?;
    let text = String::from_utf8(show.stdout).context("invalid systemctl show output")?;
    let fields = parse_systemctl_fields(&text)?;
    ensure!(
        fields.get("Id") == Some(&slice),
        "slice query identity mismatch for {slice}"
    );
    let load_state = *fields.get("LoadState").context("missing LoadState")?;
    let active_state = *fields.get("ActiveState").context("missing ActiveState")?;
    let sub_state = *fields.get("SubState").context("missing SubState")?;
    ensure!(
        matches!(
            (load_state, active_state, sub_state),
            ("loaded" | "not-found", "inactive", "dead") | ("loaded", "active", "active")
        ),
        "slice {slice} has unsettled state {load_state}/{active_state}/{sub_state}"
    );
    let job = *fields.get("Job").context("missing Job")?;
    ensure!(job.is_empty(), "slice {slice} has queued job {job}");
    let tasks = *fields.get("TasksCurrent").context("missing TasksCurrent")?;
    ensure!(
        matches!(tasks, "0" | "[not set]"),
        "slice {slice} has nonzero or unknown TasksCurrent {tasks}"
    );

    // SliceOf is the inverse of Slice=, including loaded but inactive units.
    // Checking the children matters even when the slice has no processes
    // (e.g. an active exited service). Keep the strict unit check for them.
    let children = *fields.get("SliceOf").context("missing SliceOf")?;
    for child in children.split_whitespace() {
        confirm_systemd_unit_inactive(env, child, false, true)?;
    }
    let jobs = run_systemctl_bounded(env, &["list-jobs", "--no-legend", "--plain", "--", slice])?;
    let jobs_text = String::from_utf8(jobs.stdout).context("invalid systemctl list-jobs output")?;
    ensure!(
        jobs_text.trim().is_empty(),
        "slice {slice} has pending systemd jobs"
    );

    let cgroup = *fields.get("ControlGroup").context("missing ControlGroup")?;
    verify_cgroup_empty(env, cgroup, true)?;
    // Even when systemd reports an empty ControlGroup, check the deterministic
    // slice hierarchy and every descendant (R3-M1).
    let canonical_slice_dir = base
        .join(LEGACY_ROOT_SLICE)
        .join(LEGACY_PARENT_SLICE)
        .join(slice);
    verify_cgroup_dir_empty_recursive(&canonical_slice_dir, 0)
}

/// Confirm that a single legacy `cga-*` systemd unit is inactive, has no
/// queued jobs, and has an empty (or absent) cgroup, bracketed by the daemon fence.
pub(super) fn confirm_cga_unit_inactive_with(env: &LegacySandboxEnv, unit: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        if !is_cga_unit(unit) {
            return Ok(());
        }
        let before = confirm_legacy_daemon_settled(env)?;
        let _ = confirm_systemd_unit_inactive(env, unit, false, true)?;
        let after = confirm_legacy_daemon_settled(env)?;
        ensure!(
            before == after,
            "cowboy-account-sandbox daemon changed invocation while confirming {unit}"
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (env, unit);
    Ok(())
}

/// Confirm no retired `cga-<key>-*` unit, queued job, or descendant process in
/// `cowboy-accounts-<key>.slice` remains on Linux (R2-M5, R3-M1), bracketed
/// behind the daemon fence with two `list-units` passes.
#[cfg(any(test, target_os = "linux"))]
pub(super) fn confirm_legacy_account_units_and_slice_gone(
    env: &LegacySandboxEnv,
    key: &str,
) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let base = ensure_cgroup_v2_available(env)?;
        let before = confirm_legacy_daemon_settled(env)?;
        let prefix = format!("{LEGACY_USER_PREFIX}{key}-");
        let pattern = format!("{prefix}*");
        for _ in 0..2 {
            let list = run_systemctl_bounded(
                env,
                &[
                    "list-units",
                    "--all",
                    "--type=service",
                    "--no-legend",
                    "--plain",
                    "--",
                    &pattern,
                ],
            )?;
            let text =
                String::from_utf8(list.stdout).context("invalid systemctl list-units output")?;
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                let unit = line.split_whitespace().next().unwrap_or_default();
                ensure!(
                    unit.starts_with(&prefix) && is_cga_unit(unit),
                    "unexpected systemctl listing line {line:?}"
                );
                let _ = confirm_systemd_unit_inactive(env, unit, false, true)?;
            }
        }
        let jobs = run_systemctl_bounded(
            env,
            &["list-jobs", "--no-legend", "--plain", "--", &pattern],
        )?;
        let jobs_text =
            String::from_utf8(jobs.stdout).context("invalid systemctl list-jobs output")?;
        ensure!(
            jobs_text.trim().is_empty(),
            "legacy account sandbox jobs remain queued for {pattern}"
        );

        // Also verify the stable account slice `cowboy-accounts-<key>.slice`
        // and every descendant cgroup under its real systemd hierarchy
        // (`cowboy.slice/cowboy-accounts.slice/cowboy-accounts-<key>.slice`, R3-M1).
        let slice = format!("{LEGACY_SLICE_PREFIX}{key}.slice");
        confirm_legacy_slice_empty(env, base, &slice)?;
        let after = confirm_legacy_daemon_settled(env)?;
        ensure!(
            before == after,
            "cowboy-account-sandbox daemon changed invocation while verifying legacy units"
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (env, key);
    Ok(())
}

/// Confirm a direct transient user unit (`cowboy-auth-*.service` or
/// `cowboy-usage-*.service`) has exited and its cgroup is empty; when
/// `stop_first` is true, issues a bounded blocking `systemctl --user stop`
/// first. Fails closed on any timeout, error, queued job, or populated cgroup.
pub(super) fn confirm_user_unit_exited_blocking(
    env: &LegacySandboxEnv,
    unit: &str,
    expected_cgroup: Option<&str>,
    stop_first: bool,
) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        ensure!(
            (unit.starts_with("cowboy-auth-") || unit.starts_with("cowboy-usage-"))
                && unit.ends_with(".service"),
            "unexpected transient user unit {unit}"
        );
        let _ = ensure_cgroup_v2_available(env)?;
        if stop_first {
            // `systemctl --user stop` returns nonzero if a `--collect` unit is
            // already gone (`not-found`); we still verify positive absence/exit
            // via `show` + `list-jobs` + recorded/deterministic cgroup emptiness.
            let _ = run_systemctl_bounded(env, &["--user", "stop", unit]);
        }
        confirm_systemd_unit_inactive(env, unit, true, true)?;
        // Even if systemd unloaded the `--collect` unit and returned an empty
        // `ControlGroup=`, verify its bound (or deterministic `app.slice`)
        // cgroup directory is absent or empty on cgroup v2 (R3-H8).
        let bound_cgroup = match expected_cgroup {
            Some(path) if !path.is_empty() => path.to_owned(),
            _ => expected_user_unit_cgroup_blocking(env, unit)?
                .context("transient user unit cgroup identity unavailable")?,
        };
        verify_cgroup_empty(env, &bound_cgroup, true)?;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (env, unit, expected_cgroup, stop_first);
    Ok(())
}
