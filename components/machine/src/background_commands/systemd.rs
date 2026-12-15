//! Systemd user-unit integration for Target Machine background commands
//! (`cowboy-background.slice`, sibling of `cowboy-agents.slice`).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use tokio::process::Command;

use super::runner::{BG_RUNNER_SUBCOMMAND, RUNNER_PROTOCOL_VERSION};

/// True sibling slice under `cowboy.slice` (NEVER nested under `cowboy-agents.slice`).
pub const BACKGROUND_SLICE: &str = "cowboy-background.slice";
/// Prefix for every transient background command systemd unit.
pub const UNIT_PREFIX: &str = "cowboy-bg-";
/// Per-unit hard memory limit matching `cowboy-background.slice` (20 GiB).
pub const UNIT_MEMORY_MAX: &str = "20G";
/// Per-unit swap limit (2 GiB).
pub const UNIT_MEMORY_SWAP_MAX: &str = "2G";
/// Per-unit PID/tasks limit.
pub const UNIT_TASKS_MAX: &str = "2048";
/// Lower CPU weight than interactive control services.
pub const UNIT_CPU_WEIGHT: &str = "50";

#[must_use]
pub fn unit_name(ns_tag: &str, command_id: &str) -> String {
    format!("{UNIT_PREFIX}{ns_tag}-{command_id}.service")
}

#[must_use]
pub fn probe_unit_name(ns_tag: &str, probe_id: &str) -> String {
    format!("{UNIT_PREFIX}{ns_tag}-probe-{probe_id}.service")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitState {
    Active,
    Inactive,
    FailedOom,
    FailedOther,
}

/// Verify that `cowboy-background.slice` is backed by a real configured unit
/// file (`FragmentPath` non-empty) and enforces finite `MemoryMax`,
/// `MemorySwapMax`, and `TasksMax` limits (preventing auto-created unlimited
/// slices on unconfigured hosts).
pub async fn verify_background_slice_configured() -> Result<()> {
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new("systemctl")
            .args([
                "--user",
                "show",
                BACKGROUND_SLICE,
                "--property=FragmentPath",
                "--property=MemoryMax",
                "--property=MemorySwapMax",
                "--property=TasksMax",
            ])
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .context("timed out querying cowboy-background.slice")?
    .context("running systemctl --user show cowboy-background.slice")?;
    ensure!(
        output.status.success(),
        "systemctl --user show {BACKGROUND_SLICE} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let text = String::from_utf8_lossy(&output.stdout);
    parse_and_validate_slice_properties(&text)
}

/// Pure parser for `systemctl --user show` output so slice validation is
/// unit-testable without invoking systemd.
pub fn parse_and_validate_slice_properties(output: &str) -> Result<()> {
    let mut fragment_path = None;
    let mut memory_max = None;
    let mut memory_swap_max = None;
    let mut tasks_max = None;
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "FragmentPath" => fragment_path = Some(value),
            "MemoryMax" => memory_max = Some(value),
            "MemorySwapMax" => memory_swap_max = Some(value),
            "TasksMax" => tasks_max = Some(value),
            _ => {}
        }
    }
    let fragment = fragment_path.unwrap_or("");
    ensure!(
        !fragment.is_empty(),
        "{BACKGROUND_SLICE} has no configured unit file (FragmentPath is empty)"
    );
    for (name, raw) in [
        ("MemoryMax", memory_max),
        ("MemorySwapMax", memory_swap_max),
        ("TasksMax", tasks_max),
    ] {
        let Some(val) = raw else {
            bail!("{BACKGROUND_SLICE} missing {name}");
        };
        ensure!(
            is_finite_systemd_limit(val),
            "{BACKGROUND_SLICE} {name}={val:?} must be a finite positive limit"
        );
    }
    Ok(())
}

#[must_use]
fn is_finite_systemd_limit(raw: &str) -> bool {
    if raw.is_empty() || raw == "infinity" || raw == "max" {
        return false;
    }
    match raw.parse::<u64>() {
        Ok(value) => value > 0 && value < u64::MAX,
        Err(_) => false,
    }
}

/// Launch `unit` inside `cowboy-background.slice`.
pub async fn start_unit(binary: &Path, unit: &str, spec_path: &Path) -> Result<String> {
    let unit = unit.to_owned();
    // Preserve the Machine process's existing log wiring, not an unrelated
    // environment inherited from the user service manager.
    let logs = if let Some(directory) = crate::logs::directory_override() {
        ["MATRIX_LOGS_DIR", "COWBOY_LOGS_DIR"]
            .map(|name| {
                let mut assignment = std::ffi::OsString::from(format!("--setenv={name}="));
                assignment.push(&directory);
                assignment
            })
            .to_vec()
    } else {
        vec![std::ffi::OsString::from(
            "--property=UnsetEnvironment=MATRIX_LOGS_DIR COWBOY_LOGS_DIR",
        )]
    };
    let status = tokio::time::timeout(
        Duration::from_secs(10),
        Command::new("systemd-run")
            .args([
                "--user",
                "--quiet",
                "--collect",
                "--service-type=exec",
                "--property=Restart=no",
                "--property=KillMode=control-group",
                "--property=OOMPolicy=kill",
                "--property=TimeoutStopSec=15s",
                "--property=Delegate=yes",
                &format!("--property=Slice={BACKGROUND_SLICE}"),
                "--property=MemoryHigh=infinity",
                &format!("--property=MemoryMax={UNIT_MEMORY_MAX}"),
                &format!("--property=MemorySwapMax={UNIT_MEMORY_SWAP_MAX}"),
                &format!("--property=TasksMax={UNIT_TASKS_MAX}"),
                &format!("--property=CPUWeight={UNIT_CPU_WEIGHT}"),
                &format!("--unit={unit}"),
            ])
            .args(logs)
            .arg(binary)
            .args([
                BG_RUNNER_SUBCOMMAND,
                "--protocol",
                &RUNNER_PROTOCOL_VERSION.to_string(),
                "--spec",
            ])
            .arg(spec_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output(),
    )
    .await
    .context("timed out launching systemd background-command unit")?
    .context("spawning systemd-run --user")?;
    ensure!(
        status.status.success(),
        "systemd-run failed for {unit}: {}",
        String::from_utf8_lossy(&status.stderr).trim()
    );
    Ok(unit)
}

/// Query current runtime state of a transient `cowboy-bg-*` / `cowboy-wf-*` unit.
/// Fails closed with `Err` whenever `systemctl --user show` exits non-zero or
/// omits an explicit `ActiveState=` line, so user-bus outages or manager re-execs
/// are never misinterpreted as `UnitState::Inactive`.
pub async fn query_unit_state(unit: &str) -> Result<UnitState> {
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new("systemctl")
            .args([
                "--user",
                "show",
                unit,
                "--property=ActiveState",
                "--property=Result",
            ])
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .context("timed out querying background-command unit")?
    .context("running systemctl --user show")?;
    ensure!(
        output.status.success(),
        "systemctl --user show failed for {unit} (status={:?}): {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let mut active_state: Option<&str> = None;
    let mut result = "";
    for line in text.lines() {
        if let Some(val) = line.strip_prefix("ActiveState=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                active_state = Some(trimmed);
            }
        } else if let Some(val) = line.strip_prefix("Result=") {
            result = val.trim();
        }
    }
    let Some(state) = active_state else {
        anyhow::bail!("systemctl --user show for {unit} omitted ActiveState=");
    };
    Ok(match state {
        "active" | "activating" | "reloading" | "deactivating" => UnitState::Active,
        "failed" if result == "oom-kill" => UnitState::FailedOom,
        "failed" => UnitState::FailedOther,
        "inactive" => UnitState::Inactive,
        other => anyhow::bail!("unexpected ActiveState={other:?} for {unit}"),
    })
}

/// Stop `cowboy-bg-<id>.service` and verify it is no longer active.
pub async fn stop_unit(unit: &str) -> Result<bool> {
    let _ = tokio::time::timeout(
        Duration::from_secs(20),
        Command::new("systemctl")
            .args(["--user", "stop", unit])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await;
    Ok(!matches!(query_unit_state(unit).await?, UnitState::Active))
}

/// Verify a terminal background-command unit is inactive and has no live
/// processes remaining in its cgroup (allowing `cleanup_confirmed=false` to
/// recover cleanly once D-state or lingering tasks exit).
pub async fn verify_unit_cleaned(unit: &str) -> bool {
    if matches!(query_unit_state(unit).await, Ok(UnitState::Active) | Err(_)) {
        return false;
    }
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new("systemctl")
            .args(["--user", "show", unit, "--property=ControlGroup"])
            .stdin(Stdio::null())
            .output(),
    )
    .await;
    let Ok(Ok(out)) = output else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let cg = text
        .lines()
        .find_map(|line| line.strip_prefix("ControlGroup="))
        .map(str::trim)
        .unwrap_or("");
    if cg.is_empty() {
        return true;
    }
    let procs = Path::new("/sys/fs/cgroup")
        .join(cg.trim_start_matches('/'))
        .join("cgroup.procs");
    match std::fs::read_to_string(&procs) {
        Ok(contents) => contents.trim().is_empty(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

/// List all currently active `cowboy-bg-<ns_tag>-*.service` unit names under
/// `systemd --user` belonging to this namespace, excluding self-probe units.
pub async fn list_active_bg_units(ns_tag: &str) -> Result<Vec<String>> {
    let prefix = format!("{UNIT_PREFIX}{ns_tag}-");
    let probe_prefix = format!("{UNIT_PREFIX}{ns_tag}-probe-");
    let pattern = format!("{prefix}*.service");
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new("systemctl")
            .args([
                "--user",
                "list-units",
                "--type=service",
                "--state=active,activating,deactivating",
                "--no-legend",
                "--plain",
                &pattern,
            ])
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .context("timed out listing active cowboy-bg units")?
    .context("running systemctl --user list-units")?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut units = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.split_whitespace().next()
            && name.starts_with(&prefix)
            && !name.starts_with(&probe_prefix)
            && name.ends_with(".service")
        {
            units.push(name.to_owned());
        }
    }
    Ok(units)
}
