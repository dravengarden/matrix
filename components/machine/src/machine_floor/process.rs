//! No credential values in argv. Forward only names from the prepared
//! environment, then rebuild that closed environment inside the restricted unit.
#[path = "lease_watchdog.rs"]
pub mod lease_watchdog;

use super::*;
use std::time::Duration;
#[cfg(test)]
tokio::task_local!(pub(crate) static TEST_RUNNER: String);
fn unit_args(env: &mut BTreeMap<String, String>, plugin: bool) -> Result<(String, Vec<String>)> {
    #[cfg(test)]
    let runner = TEST_RUNNER.try_with(Clone::clone).ok();
    #[cfg(not(test))]
    let runner: Option<String> = None;
    ensure!(
        runner.is_some() || witness::capable(),
        "machine_floor_failed_confinement"
    );
    let unit = format!(
        "cowboy-auth-floor-{}.service",
        uuid::Uuid::new_v4().simple()
    );
    let mut args = restricted_args(env, plugin)?;
    if let Some(path) = runner {
        args[0] = path;
    }
    args.insert(1, format!("--unit={unit}"));
    Ok((unit, args))
}
fn restricted_args(env: &mut BTreeMap<String, String>, plugin: bool) -> Result<Vec<String>> {
    env.retain(|name, _| {
        !matches!(
            name.to_ascii_lowercase().as_str(),
            "http_proxy" | "https_proxy" | "all_proxy"
        )
    });
    let names: Vec<_> = env.keys().cloned().collect();
    ensure!(
        names
            .iter()
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')),
        "invalid helper environment"
    );
    let mut args: Vec<_> = [
        "systemd-run",
        "--user",
        "--slice=app.slice",
        "--quiet",
        "--wait",
        "--pipe",
        "--collect",
        "--service-type=exec",
        "--property=KillMode=control-group",
        "--property=RuntimeMaxSec=120s",
        "--property=TimeoutStopSec=5s",
        PROPERTY,
        UNSET,
    ]
    .into_iter()
    .map(String::from)
    .collect();
    args.extend(names.iter().map(|key| format!("--setenv={key}")));
    args.extend([
        "--".into(),
        std::env::current_exe()?
            .to_str()
            .context("invalid resident path")?
            .into(),
        if plugin {
            "__matrix-floor-plugin"
        } else {
            "__matrix-floor-exec"
        }
        .into(),
        serde_json::to_string(&names)?,
    ]);
    for key in ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS", "PATH"] {
        if let Ok(value) = std::env::var(key) {
            env.entry(key.into()).or_insert(value);
        }
    }
    Ok(args)
}
pub fn plugin(
    id: &str,
    command: &mut Vec<String>,
    env: &mut BTreeMap<String, String>,
) -> Result<Option<String>> {
    plugin_until(id, command, None, env)
}

pub fn plugin_until(
    id: &str,
    command: &mut Vec<String>,
    expires_at_ms: Option<i64>,
    env: &mut BTreeMap<String, String>,
) -> Result<Option<String>> {
    if required(id) {
        check(id)?;
        let (unit, mut wrapped) = unit_args(env, true)?;
        wrapped.push(serde_json::to_string(&expires_at_ms)?);
        wrapped.append(command);
        *command = wrapped;
        return Ok(Some(unit));
    }
    Ok(None)
}

pub fn helper(command: &mut tokio::process::Command) -> Result<String> {
    let original = command.as_std();
    let mut env = BTreeMap::new();
    for (key, value) in original.get_envs() {
        if let Some(value) = value {
            env.insert(
                key.to_str().context("invalid environment name")?.to_owned(),
                value
                    .to_str()
                    .context("invalid environment value")?
                    .to_owned(),
            );
        }
    }
    let (unit, args) = unit_args(&mut env, false)?;
    let mut wrapped = tokio::process::Command::new(&args[0]);
    if let Some(dir) = original.get_current_dir() {
        wrapped.current_dir(dir).arg("--same-dir");
    }
    wrapped
        .args(&args[1..])
        .arg(original.get_program())
        .args(original.get_args())
        .env_clear()
        .envs(env);
    *command = wrapped;
    Ok(unit)
}

fn main_pid_matches(text: &str, pid: Option<u32>) -> bool {
    pid.is_some_and(|p| p > 0 && text.lines().any(|s| s == format!("MainPID={p}")))
}

fn verify_unit_pid_output(status_success: bool, text: &str, pid: Option<u32>) -> Result<()> {
    ensure!(
        status_success && main_pid_matches(text, pid),
        "machine_floor_failed_confinement"
    );
    Ok(())
}

pub async fn verify_unit_pid(unit: &str, pid: Option<u32>) -> Result<()> {
    let output = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::process::Command::new("systemctl")
            .args(["--user", "show", "--property=MainPID", "--", unit])
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    let text = std::str::from_utf8(&output.stdout)?;
    verify_unit_pid_output(output.status.success(), text, pid)
}

pub async fn verify_unit(unit: &str, pid: Option<u32>) -> Result<()> {
    let output = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::process::Command::new("systemctl")
            .args([
                "--user",
                "show",
                "--property=RestrictAddressFamilies,MainPID",
                "--",
                unit,
            ])
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    let text = std::str::from_utf8(&output.stdout)?;
    let families = text
        .lines()
        .find_map(|s| s.strip_prefix("RestrictAddressFamilies="))
        .context("missing confinement")?;
    ensure!(
        output.status.success()
            && families
                .split_whitespace()
                .collect::<std::collections::BTreeSet<_>>()
                == ["AF_INET", "AF_UNIX", "AF_NETLINK"].into_iter().collect()
            && main_pid_matches(text, pid),
        "machine_floor_failed_confinement"
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn anthropic_never_leaves_floor_machine_floor_helper_argv() {
    for plugin in [false, true] {
        let mut env = BTreeMap::from([
            ("API_KEY".into(), "secret-value".into()),
            ("https_proxy".into(), "proxy-value".into()),
        ]);
        let args = restricted_args(&mut env, plugin).unwrap();
        assert_eq!(args[0], "systemd-run");
        assert!(args.iter().any(|s| s == PROPERTY));
        assert!(args.iter().any(|s| s == "--setenv=API_KEY"));
        assert!(!env.contains_key("https_proxy"));
        assert!(!args.join(" ").contains("-value"));
    }
}

#[cfg(test)]
#[test]
fn verify_unit_pid_output_requires_success_and_nonzero_exact_main_pid() {
    assert!(verify_unit_pid_output(true, "MainPID=4242\n", Some(4242)).is_ok());
    assert!(verify_unit_pid_output(true, "ActiveState=active\nMainPID=4242\n", Some(4242)).is_ok());
    assert!(verify_unit_pid_output(true, "MainPID=9999\n", Some(4242)).is_err());
    assert!(verify_unit_pid_output(true, "MainPID=42420\n", Some(4242)).is_err());
    assert!(verify_unit_pid_output(true, "MainPID=0\n", Some(0)).is_err());
    assert!(verify_unit_pid_output(true, "MainPID=0\n", Some(4242)).is_err());
    assert!(verify_unit_pid_output(true, "ActiveState=active\n", Some(4242)).is_err());
    assert!(verify_unit_pid_output(true, "", Some(4242)).is_err());
    assert!(verify_unit_pid_output(true, "MainPID=4242\n", None).is_err());
    assert!(verify_unit_pid_output(false, "MainPID=4242\n", Some(4242)).is_err());
}
