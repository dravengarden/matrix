//! Install-time probes of a staged Provider runtime.
//!
//! No vendor code of an `account_sandbox_v1` Provider runs as the Machine
//! user, not even a `--version`: its components and launcher are not probed
//! on the host. The daemon probes the generation's registered runtime instead
//! (`probe_runtime`), in a confined unit of its own probe identity rather
//! than a real account, before the generation's first account unit
//! (`account_sandbox_connection`); a failed or unavailable probe refuses the
//! generation.
use super::*;
use std::os::unix::process::CommandExt as _;
use std::sync::Arc;

fn configure_home(command: &mut tokio::process::Command, home: &StagedProbeHome) {
    command
        .current_dir(&home.0)
        .env_clear()
        .env("HOME", &home.0)
        .env("XDG_CONFIG_HOME", home.0.join(".config"))
        .env("XDG_CACHE_HOME", home.0.join(".cache"))
        .env("XDG_DATA_HOME", home.0.join(".local/share"))
        .env("XDG_STATE_HOME", home.0.join(".local/state"))
        .env("TMPDIR", &home.0);
    for name in ["PATH", "SSL_CERT_FILE", "SSL_CERT_DIR", "NIX_SSL_CERT_FILE"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
}

tokio::task_local! {pub(super) static INSTALL_PROVIDER:(String,PathBuf);}
fn wrap_probe(
    command: &mut tokio::process::Command,
    home: Option<&Arc<StagedProbeHome>>,
) -> Result<Option<FloorUnit>> {
    if let Ok(provider) = INSTALL_PROVIDER.try_with(|p| p.0.clone())
        && crate::machine_floor::required(&provider)
    {
        crate::machine_floor::check(&provider)?;
        let home = if let Some(home) = home {
            Arc::clone(home)
        } else {
            let home = Arc::new(component_probe_home()?);
            configure_home(command, &home);
            home
        };
        return Ok(Some(
            FloorUnit::helper(&provider, command)?.retain_home(home),
        ));
    }
    Ok(None)
}
/// Probe the staged launch command, except for an account-sandboxed Provider.
/// Returns `true` when the platform confirmed every probe descendant exited
/// (either no host probe ran or kernel cgroup containment finished cleanly).
pub(super) async fn probe_provider_runtime(
    runtime: &RuntimeContract,
    command: &Path,
) -> Result<bool> {
    ensure!(
        runtime.protocol == "agent-client-protocol-1.3",
        "unsupported Provider driver protocol"
    );
    if runtime.isolation == Some(cowboy_provider_sdk::RuntimeIsolationPolicy::AccountSandboxV1) {
        anyhow::bail!("Provider generation requires retired account_sandbox_v1 isolation");
    }
    let mut cmd = tokio::process::Command::new(command);
    cmd.arg("--version");
    let unit = wrap_probe(&mut cmd, None)?;
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    cmd.as_std_mut().process_group(0);
    let containment = crate::cgroup::containment::Containment::prepare(&mut cmd).ok();
    let child = cmd
        .spawn()
        .with_context(|| format!("starting Provider entrypoint {}", command.display()))?;
    let process_group = child
        .id()
        .map(crate::plugin_process::PluginProcessGroup::new);
    let output = tokio::time::timeout(PROVIDER_PROBE_TIMEOUT, child.wait_with_output())
        .await
        .context("Provider staged probe timed out")?
        .with_context(|| format!("waiting for Provider entrypoint {}", command.display()))?;
    drop(process_group);
    FloorUnit::finish_optional(unit).await?;
    let tree_exit_confirmed = match containment {
        Some(group) => group.finish().await.is_ok(),
        None => false,
    };
    ensure!(
        output.status.success(),
        "Provider staged probe exited {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(tree_exit_confirmed)
}

pub(super) async fn probe_released_component(
    executable: &Path,
    artifact: &ReleasedPrivateComponent,
) -> Result<bool> {
    let home = Arc::new(component_probe_home()?);
    let mut unit = None;
    let mut child = None;
    let mut containment = None;
    for attempt in 0..=4 {
        let mut command = tokio::process::Command::new(executable);
        command.args(&artifact.probe.args);
        configure_home(&mut command, &home);
        unit = wrap_probe(&mut command, Some(&home))?;
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        command.as_std_mut().process_group(0);
        let prepared_containment =
            crate::cgroup::containment::Containment::prepare(&mut command).ok();
        match command.spawn() {
            Ok(spawned) => {
                child = Some(spawned);
                containment = prepared_containment;
                break;
            }
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempt < 4 => {
                FloorUnit::finish_optional(unit.take()).await?;
                tokio::time::sleep(Duration::from_millis(5_u64 << attempt)).await;
            }
            Err(error) => {
                return Err(error).context("starting staged Provider component probe");
            }
        }
    }
    let mut child = child.context("starting staged Provider component probe")?;
    let process_group = child
        .id()
        .map(crate::plugin_process::PluginProcessGroup::new);
    let status = if let Ok(status) = tokio::time::timeout(
        Duration::from_millis(artifact.probe.timeout_ms),
        child.wait(),
    )
    .await
    {
        status.context("waiting for staged Provider component probe")?
    } else {
        let _ = child.kill().await;
        drop(process_group);
        if let Some(group) = containment {
            let _ = group.finish().await;
        }
        bail!("staged Provider component probe timed out");
    };
    drop(process_group);
    FloorUnit::finish_optional(unit).await?;
    let tree_exit_confirmed = match containment {
        Some(group) => group.finish().await.is_ok(),
        None => false,
    };
    ensure!(
        status.success(),
        "staged Provider component probe exited {status}"
    );
    Ok(tree_exit_confirmed)
}

fn component_probe_home() -> Result<StagedProbeHome> {
    let directory = INSTALL_PROVIDER
        .try_with(|p| p.1.clone())
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(format!(
            "cowboy-component-probe-{:032x}",
            rand::random::<u128>()
        ));
    fs::DirBuilder::new().mode(0o700).create(&directory)?;
    let home = StagedProbeHome(directory);
    Ok(home)
}
#[cfg(test)]
#[test]
fn machine_floor_private_probe_home_is_shared_and_removed() {
    use std::os::unix::fs::PermissionsExt;
    let state = tempfile::tempdir().unwrap();
    INSTALL_PROVIDER.sync_scope(("claude-code".into(), state.path().into()), || {
        let home = component_probe_home().unwrap();
        let path = home.0.clone();
        assert_eq!(path.parent(), Some(state.path()));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        drop(home);
        assert!(!path.exists());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_launcher_probe_is_skipped_only_for_sandboxed_providers() {
        let root = tempfile::tempdir().unwrap();
        let launcher = root.path().join("launcher");
        let touched = root.path().join("touched");
        fs::write(
            &launcher,
            format!("#!/bin/sh\ntouch {}\n", touched.display()),
        )
        .unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
        let authored: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../plugins/antigravity/provider.json"
        ))
        .unwrap();
        let mut runtime: RuntimeContract =
            serde_json::from_value(authored["runtime"].clone()).unwrap();
        runtime.isolation = Some(cowboy_provider_sdk::RuntimeIsolationPolicy::AccountSandboxV1);
        assert!(probe_provider_runtime(&runtime, &launcher).await.is_err());
        assert!(!touched.exists());
        runtime.isolation = None;
        probe_provider_runtime(&runtime, &launcher).await.unwrap();
        assert!(touched.exists());
    }
}
