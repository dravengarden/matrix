//! First-class `named-native` usage collector running directly inside the
//! named account's Machine-local `native/home`, enforcing `ipv4_only_v1` via a
//! transient `systemd-run --user` unit and confirming cgroup exit via
//! `DirectUsageUnitRecord` (`usage-unit.json`). Excluded from Service/default
//! usage routing.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const DIRECT_USAGE_UNIT_FILE: &str = "usage-unit.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectUsageUnitRecord {
    schema: u32,
    unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cgroup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    boot: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launcher_owner: Option<crate::cgroup::ProcessOwner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launcher_containment: Option<crate::cgroup::ContainmentIdentity>,
}

fn current_linux_boot_id() -> Option<uuid::Uuid> {
    #[cfg(target_os = "linux")]
    {
        fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .and_then(|raw| raw.trim().parse::<uuid::Uuid>().ok())
            .filter(|id| !id.is_nil())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn unit_boot_superseded(recorded: Option<uuid::Uuid>) -> bool {
    matches!(
        (recorded, current_linux_boot_id()),
        (Some(old), Some(now)) if old != now
    )
}

impl MachinePluginStore {
    fn read_direct_usage_unit_locked(
        &self,
        account_id: &ProviderAccountId,
    ) -> Result<Option<DirectUsageUnitRecord>> {
        let dir = self.account_control_dir(account_id);
        let path = dir.join(DIRECT_USAGE_UNIT_FILE);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            result => ensure!(result?.is_file(), "invalid direct usage unit record"),
        }
        let bytes = native_identity::read_login_file(&dir, DIRECT_USAGE_UNIT_FILE, 4096)?;
        let record: DirectUsageUnitRecord =
            serde_json::from_slice(&bytes).context("corrupt direct usage unit record")?;
        ensure!(
            record.schema == 1
                && record.unit.starts_with("cowboy-usage-")
                && record.unit.ends_with(".service"),
            "invalid direct usage unit record scope"
        );
        Ok(Some(record))
    }

    fn record_direct_usage_unit_locked(
        &self,
        account_id: &ProviderAccountId,
        unit: &str,
        cgroup: Option<&str>,
        launcher: Option<&crate::cgroup::ContainmentIdentity>,
    ) -> Result<()> {
        let controls_root = self.auth_base.join("account-controls");
        let dir = self.account_control_dir(account_id);
        for candidate in [&controls_root, &dir] {
            crate::provider_account::prepare_private_directory(candidate)?;
        }
        // R4-F8: Do NOT record `launcher.owner()` (the resident Machine daemon
        // PID) as `launcher_owner`; `launcher_containment` proves launcher
        // process-tree termination on the same boot without waiting for the
        // daemon itself to exit.
        let record = DirectUsageUnitRecord {
            schema: 1,
            unit: unit.to_owned(),
            cgroup: cgroup.map(str::to_owned),
            boot: current_linux_boot_id(),
            launcher_owner: None,
            launcher_containment: launcher.cloned(),
        };
        atomic_write(
            &dir.join(DIRECT_USAGE_UNIT_FILE),
            &serde_json::to_vec(&record)?,
            0o600,
        )?;
        self.sync_account_control_ancestors(&dir)
    }

    fn clear_direct_usage_unit_locked(&self, account_id: &ProviderAccountId) -> Result<()> {
        let dir = self.account_control_dir(account_id);
        let path = dir.join(DIRECT_USAGE_UNIT_FILE);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        self.sync_account_control_ancestors(&dir)
    }

    /// Synchronous quiescence check (caller holds `auth_candidates`): fails
    /// closed whenever a same-boot (or unknown-boot) `cowboy-usage-*` record
    /// remains unresolved on disk (R2-H2).
    pub(in crate::machine_plugins) fn ensure_direct_usage_unit_absent_locked(
        &self,
        account_id: &ProviderAccountId,
    ) -> Result<()> {
        let Some(record) = self.read_direct_usage_unit_locked(account_id)? else {
            return Ok(());
        };
        if unit_boot_superseded(record.boot) {
            self.clear_direct_usage_unit_locked(account_id)?;
            return Ok(());
        }
        bail!(
            "direct native usage unit {} exit is unconfirmed",
            record.unit
        );
    }

    /// Stop and verify exit of any durably recorded `cowboy-usage-*` unit for
    /// `account_id`, acquiring the per-account observation lock first.
    pub async fn reconcile_direct_usage_unit(&self, account_id: &ProviderAccountId) -> Result<()> {
        let obs = self
            .native_observations
            .account(account_id)
            .lock_owned()
            .await;
        self.reconcile_direct_usage_unit_locked(account_id, &obs)
            .await
    }

    /// Reconcile an abandoned same-boot `usage-unit.json` during native
    /// conversation GC without waiting on a live usage collector (R5-M6).
    /// Returns `Ok(false)` immediately when a collector currently holds the
    /// account observation lock; otherwise reconciles under that lock and
    /// returns `Ok(true)`.
    pub async fn try_reconcile_direct_usage_unit_if_idle(
        &self,
        account_id: &ProviderAccountId,
    ) -> Result<bool> {
        let Ok(obs) = self
            .native_observations
            .account(account_id)
            .try_lock_owned()
        else {
            return Ok(false);
        };
        self.reconcile_direct_usage_unit_locked(account_id, &obs)
            .await?;
        Ok(true)
    }

    /// Stop and verify exit of any durably recorded `cowboy-usage-*` unit for
    /// `account_id` while the caller holds the per-account observation lock,
    /// clearing `usage-unit.json` only after confirmed exit.
    pub async fn reconcile_direct_usage_unit_locked(
        &self,
        account_id: &ProviderAccountId,
        _observation: &tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<()> {
        let record = {
            let _guard = self.auth_candidates.lock();
            self.read_direct_usage_unit_locked(account_id)?
        };
        let Some(record) = record else {
            return Ok(());
        };
        if unit_boot_superseded(record.boot) {
            let _guard = self.auth_candidates.lock();
            if self.read_direct_usage_unit_locked(account_id)?.as_ref() == Some(&record) {
                self.clear_direct_usage_unit_locked(account_id)?;
            }
            return Ok(());
        }
        // R4-F8: Under the per-account observation lock, terminate and verify
        // removal of the launcher containment cgroup BEFORE checking the pinned
        // systemd unit so a live `systemd-run` launcher cannot submit the unit
        // after recovery observes `not-found` — without waiting for the
        // resident Machine daemon itself to exit on the same boot. When a
        // distinct launcher process owner is recorded (not the containment
        // creator PID), require process-level exit proof as well.
        if let Some(identity) = &record.launcher_containment {
            identity.terminate().await?;
            if let Some(owner) = &record.launcher_owner
                && owner != identity.owner()
            {
                ensure!(
                    owner.exited()?,
                    "direct native usage launcher process is still active"
                );
            }
        } else if let Some(owner) = &record.launcher_owner {
            ensure!(
                owner.exited()?,
                "direct native usage launcher process is still active"
            );
        }
        self.confirm_user_systemd_unit_exited(&record.unit, record.cgroup.as_deref(), true)
            .await?;
        let _guard = self.auth_candidates.lock();
        if self.read_direct_usage_unit_locked(account_id)?.as_ref() == Some(&record) {
            self.clear_direct_usage_unit_locked(account_id)?;
        }
        Ok(())
    }

    /// Collect quota for a `named-native` Provider directly inside the named
    /// account's Machine-local `native/home`, enforcing `ipv4_only_v1` on
    /// Linux via a transient `systemd-run --user` unit with durable cgroup
    /// exit confirmation (`DirectUsageUnitRecord`).
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(super) async fn collect_named_native_usage(
        &self,
        invocation: &impl DirectUsageAdmission,
        command: &Path,
        args: &[String],
        home: &Path,
        network: Option<cowboy_provider_sdk::RuntimeNetworkPolicy>,
        observation: &tokio::sync::OwnedMutexGuard<()>,
        lifecycle: &mut Option<super::LifecycleGuard>,
        release_lifecycle_on_spawn: bool,
        cancel_tx: Arc<tokio::sync::watch::Sender<u64>>,
        cancel_rx: tokio::sync::watch::Receiver<u64>,
    ) -> Result<Value> {
        let (cmd, unit_guard) = direct_named_native_usage_command(
            invocation.provider_id(),
            command,
            args,
            home,
            network,
        )?;
        self.run_named_native_usage_command(
            invocation,
            cmd,
            unit_guard,
            observation,
            lifecycle,
            release_lifecycle_on_spawn,
            cancel_tx,
            cancel_rx,
        )
        .await
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn run_named_native_usage_command(
        &self,
        invocation: &impl DirectUsageAdmission,
        mut cmd: tokio::process::Command,
        mut unit_guard: UsageUnitGuard,
        observation: &tokio::sync::OwnedMutexGuard<()>,
        lifecycle: &mut Option<super::LifecycleGuard>,
        release_lifecycle_on_spawn: bool,
        cancel_tx: Arc<tokio::sync::watch::Sender<u64>>,
        mut cancel_rx: tokio::sync::watch::Receiver<u64>,
    ) -> Result<Value> {
        let _cancel_tx = cancel_tx;
        let account_id = invocation.account_id();
        // Reconcile any previously unconfirmed transient usage unit first.
        self.reconcile_direct_usage_unit_locked(account_id, observation)
            .await
            .context("native_usage_busy")?;
        let remaining = invocation.remaining()?.min(Duration::from_secs(25));
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        // Pin deterministic `app.slice` cgroup AND prepare launcher containment
        // before spawning `systemd-run --user` (R3-H4, R3-H8).
        let launcher_containment = if unit_guard.unit_name().is_some() {
            unit_guard.bind_cgroup(self).await.context(
                if crate::account_admission::current().is_some() {
                    "containment_unavailable"
                } else {
                    "native_usage_collector_unavailable"
                },
            )?;
            Some(crate::cgroup::Containment::prepare(&mut cmd).context(
                if crate::account_admission::current().is_some() {
                    "containment_unavailable"
                } else {
                    "native_usage_collector_unavailable"
                },
            )?)
        } else {
            None
        };
        let mut child = self.spawn_named_native_usage(
            invocation,
            &mut cmd,
            &mut unit_guard,
            launcher_containment.as_ref(),
            &cancel_rx,
        )?;
        invocation.process_started();
        if release_lifecycle_on_spawn {
            drop(lifecycle.take());
        }
        let mut stdout = child
            .stdout
            .take()
            .context("native_usage_collector_failed")?;
        let read_task = tokio::spawn(async move {
            use tokio::io::AsyncReadExt as _;
            let mut buf = Vec::new();
            let limit = 256 * 1024_u64;
            let n = (&mut stdout).take(limit + 1).read_to_end(&mut buf).await?;
            ensure!(n as u64 <= limit, "usage report exceeded output limit");
            Ok::<Vec<u8>, anyhow::Error>(buf)
        });
        let outcome: Result<std::process::ExitStatus, &'static str> = tokio::select! {
            waited = tokio::time::timeout(remaining, child.wait()) => {
                match waited {
                    Ok(Ok(status)) => Ok(status),
                    Ok(Err(_)) => Err("native_usage_collector_failed"),
                    Err(_) => Err("native_usage_busy"),
                }
            }
            _ = cancel_rx.changed() => Err("native_usage_busy"),
        };
        let status = match outcome {
            Ok(status) => {
                let launcher_done = match launcher_containment {
                    Some(guard) => guard.finish().await.is_ok(),
                    None => true,
                };
                let unit_done = unit_guard.finish(self, false).await.is_ok();
                if !(launcher_done && unit_done) {
                    read_task.abort();
                    bail!("native_usage_collector_failed");
                }
                let _guard = self.auth_candidates.lock();
                let _ = self.clear_direct_usage_unit_locked(account_id);
                status
            }
            Err(code) => {
                let _ = child.start_kill();
                let launcher_done = match launcher_containment {
                    Some(guard) => guard.finish().await.is_ok(),
                    None => true,
                };
                let child_reaped = tokio::time::timeout(Duration::from_secs(5), child.wait())
                    .await
                    .is_ok_and(|res| res.is_ok());
                let unit_stopped = unit_guard.finish(self, true).await.is_ok();
                read_task.abort();
                if launcher_done && child_reaped && unit_stopped {
                    let _guard = self.auth_candidates.lock();
                    let _ = self.clear_direct_usage_unit_locked(account_id);
                }
                bail!(code);
            }
        };
        let output = tokio::time::timeout(Duration::from_secs(2), read_task)
            .await
            .context("native_usage_collector_failed")?
            .context("native_usage_collector_failed")?
            .context("native_usage_collector_failed")?;
        match interpret_antigravity_usage(status.code(), &output)? {
            DirectUsageOutcome::AuthenticationRequired => {
                bail!("native_usage_authentication_required");
            }
            DirectUsageOutcome::Throttled => {
                bail!("native_usage_throttled");
            }
            DirectUsageOutcome::LocationUnsupported => {
                bail!("native_usage_location_unsupported");
            }
            DirectUsageOutcome::Available(quota) => {
                Ok(json!({"status": "available", "rate_limits": rate_limits(&quota)}))
            }
        }
    }
}

struct UsageUnitGuard {
    unit: Option<String>,
    cgroup: Option<String>,
}

impl UsageUnitGuard {
    #[cfg(target_os = "linux")]
    fn new(unit: Option<String>) -> Self {
        Self { unit, cgroup: None }
    }

    fn unit_name(&self) -> Option<&str> {
        self.unit.as_deref()
    }

    fn unit_binding(&self) -> Option<(&str, Option<&str>)> {
        self.unit
            .as_deref()
            .map(|unit| (unit, self.cgroup.as_deref()))
    }

    async fn bind_cgroup(&mut self, store: &MachinePluginStore) -> Result<()> {
        if let Some(unit) = self.unit.as_deref() {
            self.cgroup = store.expected_user_systemd_unit_cgroup(unit).await?;
        }
        Ok(())
    }

    fn disarm(&mut self) {
        self.unit = None;
        self.cgroup = None;
    }

    /// Confirm the transient `cowboy-usage-*` unit and its bound cgroup have
    /// exited (stopping it first when `stop_first` is true). Disarms only on success.
    async fn finish(&mut self, store: &MachinePluginStore, stop_first: bool) -> Result<()> {
        if let Some(unit) = self.unit.as_deref() {
            store
                .confirm_user_systemd_unit_exited(unit, self.cgroup.as_deref(), stop_first)
                .await?;
            self.unit = None;
            self.cgroup = None;
        }
        Ok(())
    }
}

impl Drop for UsageUnitGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(unit) = self.unit.take() {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "stop", "--no-block", &unit])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

fn direct_named_native_usage_command(
    provider: &str,
    command: &Path,
    args: &[String],
    home: &Path,
    network: Option<cowboy_provider_sdk::RuntimeNetworkPolicy>,
) -> Result<(tokio::process::Command, UsageUnitGuard)> {
    #[cfg(not(target_os = "linux"))]
    let _ = provider;
    #[cfg(target_os = "linux")]
    if let Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1) = network {
        let unit = format!("cowboy-usage-{}.service", uuid::Uuid::new_v4().simple());
        let mut cmd = tokio::process::Command::new("systemd-run");
        cmd.env_clear();
        for outer in ["PATH", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
            if let Some(value) = std::env::var_os(outer) {
                cmd.env(outer, value);
            }
        }
        cmd.args([
            "--user",
            "--quiet",
            "--wait",
            "--pipe",
            "--collect",
            "--service-type=exec",
            "--property=KillMode=control-group",
            "--property=Restart=no",
            "--property=RuntimeMaxSec=30s",
            "--property=TimeoutStopSec=5s",
            "--property=RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK",
            crate::machine_floor::UNSET,
            "--slice=app.slice",
            &format!("--unit={unit}"),
            &format!("--working-directory={}", home.display()),
            &format!("--setenv=HOME={}", home.display()),
            "--setenv=AGY_CLI_DISABLE_AUTO_UPDATE=true",
            "--setenv=DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent/cowboy-antigravity-no-bus",
            "--setenv=LANG=C.UTF-8",
            "--setenv=TZ=UTC",
        ]);
        if let Ok(path) = std::env::var("PATH") {
            cmd.arg(format!("--setenv=PATH={path}"));
        }
        for cert_var in ["SSL_CERT_FILE", "SSL_CERT_DIR", "NIX_SSL_CERT_FILE"] {
            if let Ok(value) = std::env::var(cert_var) {
                cmd.arg(format!("--setenv={cert_var}={value}"));
            }
        }
        cmd.arg("--")
            .args(crate::machine_floor::egress_args(provider))
            .arg(command)
            .args(args);
        return Ok((cmd, UsageUnitGuard::new(Some(unit))));
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (command, args, home, network);
    bail!("native_usage_collector_unavailable")
}

#[derive(Debug, PartialEq)]
enum DirectUsageOutcome {
    Available(Value),
    AuthenticationRequired,
    Throttled,
    LocationUnsupported,
}

fn interpret_antigravity_usage(exit: Option<i32>, output: &[u8]) -> Result<DirectUsageOutcome> {
    use crate::machine_protocol::portable_usage::{contains_http_status, provider_throttled};
    let text = String::from_utf8_lossy(output);
    let envelope = text
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| line.starts_with('{'))
        .find_map(|line| serde_json::from_str::<serde_json::Map<String, Value>>(line).ok());
    let Some(envelope) = envelope else {
        if provider_throttled(&text) {
            return Ok(DirectUsageOutcome::Throttled);
        }
        if text.contains("Authentication required")
            || text.contains("not logged in")
            || contains_http_status(&text, 401)
            || contains_http_status(&text, 403)
        {
            return Ok(DirectUsageOutcome::AuthenticationRequired);
        }
        bail!("native_usage_collector_failed");
    };
    let succeeded = exit == Some(0)
        && envelope
            .get("status")
            .is_none_or(|status| status == "SUCCESS");
    if !succeeded {
        let error = envelope
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if provider_throttled(&error) {
            return Ok(DirectUsageOutcome::Throttled);
        }
        if contains_http_status(&error, 401)
            || contains_http_status(&error, 403)
            || [
                "log in",
                "logged in",
                "authenticat",
                "sign in",
                "credential",
            ]
            .iter()
            .any(|needle| error.contains(needle))
        {
            return Ok(DirectUsageOutcome::AuthenticationRequired);
        }
        if error.contains("location") {
            return Ok(DirectUsageOutcome::LocationUnsupported);
        }
        bail!("native_usage_collector_failed");
    }
    if envelope
        .get("num_turns")
        .is_some_and(|turns| turns.as_u64() != Some(0))
    {
        bail!("native_usage_collector_failed");
    }
    let command = envelope
        .get("command")
        .and_then(Value::as_object)
        .context("native_usage_collector_failed")?;
    if command
        .get("name")
        .and_then(Value::as_str)
        .map(|name| name.trim_start_matches('/'))
        != Some("usage")
    {
        bail!("native_usage_collector_failed");
    }
    let document = match command
        .get("data")
        .context("native_usage_collector_failed")?
    {
        Value::Object(_) => command["data"].clone(),
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
            .context("native_usage_collector_failed")?,
        _ => bail!("native_usage_collector_failed"),
    };
    let quota = project_antigravity_quota(&document).context("native_usage_collector_failed")?;
    Ok(DirectUsageOutcome::Available(quota))
}

fn project_antigravity_quota(document: &Value) -> Result<Value> {
    const MAX_GROUPS: usize = 32;
    const MAX_BUCKETS: usize = 128;
    const MAX_LABEL: usize = 80;
    let groups = document
        .get("groups")
        .and_then(Value::as_array)
        .context("missing quota groups")?;
    ensure!(groups.len() <= MAX_GROUPS, "too many quota groups");
    let mut bucket_count = 0_usize;
    let mut projected = Vec::with_capacity(groups.len());
    for group in groups {
        let name =
            clean_quota_label(group.get("name"), MAX_LABEL)?.context("missing group name")?;
        let raw_buckets = match group.get("buckets") {
            None | Some(Value::Null) => &[][..],
            Some(Value::Array(items)) => items.as_slice(),
            Some(_) => bail!("invalid buckets"),
        };
        let mut buckets = Vec::with_capacity(raw_buckets.len());
        for bucket in raw_buckets {
            bucket_count += 1;
            ensure!(bucket_count <= MAX_BUCKETS, "too many quota buckets");
            let bucket_name =
                clean_quota_label(bucket.get("name"), MAX_LABEL)?.context("missing bucket name")?;
            let mut out = json!({"name": bucket_name});
            if let Some(window) = clean_quota_label(bucket.get("window"), 32)? {
                out["window"] = json!(window);
            }
            if let Some(disabled) = bucket.get("disabled") {
                out["disabled"] = json!(disabled.as_bool().context("invalid disabled flag")?);
            }
            if let Some(fraction) = bucket.get("remaining_fraction").filter(|v| !v.is_null()) {
                let value = fraction.as_f64().context("invalid remaining_fraction")?;
                ensure!(
                    value.is_finite() && (0.0..=1.0).contains(&value),
                    "remaining_fraction out of range"
                );
                out["remaining_fraction"] = json!(value);
            }
            if let Some(time) = bucket.get("reset_time").filter(|v| !v.is_null()) {
                let text = time.as_str().context("invalid reset_time")?;
                if !text.is_empty() {
                    let parsed = chrono::DateTime::parse_from_rfc3339(text)
                        .context("invalid RFC 3339 reset_time")?;
                    out["reset_at"] = json!(parsed.timestamp());
                }
            }
            buckets.push(out);
        }
        projected.push(json!({"name": name, "buckets": buckets}));
    }
    Ok(json!({"groups": projected}))
}

fn clean_quota_label(value: Option<&Value>, limit: usize) -> Result<Option<String>> {
    let text = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) => text.trim(),
        Some(_) => bail!("quota label is not a string"),
    };
    ensure!(
        !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
        "quota label has control characters"
    );
    Ok((!text.is_empty()).then(|| {
        text.chars()
            .take(limit)
            .collect::<String>()
            .trim_end()
            .to_owned()
    }))
}

/// One card row: buckets of a group sharing the same quota.
struct Row<'a> {
    names: Vec<&'a str>,
    fraction: f64,
    reset_at: Option<i64>,
    window: Option<u32>,
}

/// The quota projection as `rateLimitsByLimitId`.
pub(super) fn rate_limits(quota: &Value) -> Value {
    let mut limits = serde_json::Map::new();
    let groups = quota["groups"].as_array().map_or(&[][..], Vec::as_slice);
    for (group_index, group) in groups.iter().enumerate() {
        let Some(group_name) = group["name"].as_str() else {
            continue;
        };
        let mut rows: Vec<Row<'_>> = Vec::new();
        for bucket in group["buckets"].as_array().map_or(&[][..], Vec::as_slice) {
            let (Some(name), Some(fraction)) = (
                bucket["name"].as_str(),
                bucket["remaining_fraction"].as_f64(),
            ) else {
                continue;
            };
            if bucket["disabled"] == true {
                continue;
            }
            // An unstarted window reports 0: no reset rather than 1970.
            let reset_at = bucket["reset_at"].as_i64().filter(|at| *at > 0);
            let window = bucket["window"].as_str().and_then(window_minutes);
            match rows.iter_mut().find(|row| {
                (row.fraction - fraction).abs() < 1e-9
                    && row.reset_at == reset_at
                    && row.window == window
            }) {
                Some(row) => row.names.push(name),
                None => rows.push(Row {
                    names: vec![name],
                    fraction,
                    reset_at,
                    window,
                }),
            }
        }
        // Rows told apart by their windows keep the family name; the window
        // label follows it on the card.
        let windows_distinct = rows.iter().all(|row| row.window.is_some())
            && rows
                .iter()
                .enumerate()
                .all(|(index, row)| rows[..index].iter().all(|other| other.window != row.window));
        let single = rows.len() == 1 || windows_distinct;
        for (row_index, row) in rows.iter().enumerate() {
            let label = if single {
                group_name.to_owned()
            } else if let [name] = row.names.as_slice() {
                (*name).to_owned()
            } else {
                format!("{} +{}", row.names[0], row.names.len() - 1)
            };
            let used = ((1.0 - row.fraction) * 1000.0).round() / 10.0;
            let mut primary = json!({"usedPercent": used.clamp(0.0, 100.0)});
            if let Some(reset_at) = row.reset_at {
                primary["resetsAt"] = json!(reset_at);
            }
            if let Some(window) = row.window {
                primary["windowDurationMins"] = json!(window);
            }
            limits.insert(
                format!("{group_index:02}{row_index:02}-{}", slug(&label)),
                json!({"limitName": label, "primary": primary}),
            );
        }
    }
    json!({"rateLimitsByLimitId": limits})
}

/// Minutes of a vendor window label such as `5h`, `5 hours`, `daily` or
/// `weekly`; `None` when it names no known period.
fn window_minutes(window: &str) -> Option<u32> {
    let text = window.trim().to_ascii_lowercase();
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    let count = if digits.is_empty() {
        1
    } else {
        digits.parse::<u32>().ok().filter(|count| *count > 0)?
    };
    let unit = text[digits.len()..].trim_start_matches([' ', '-']);
    let minutes = match unit {
        "m" | "min" | "mins" | "minute" | "minutes" => 1,
        "h" | "hr" | "hrs" | "hour" | "hours" | "hourly" => 60,
        "d" | "day" | "days" | "daily" => 1440,
        "w" | "wk" | "week" | "weeks" | "weekly" => 10_080,
        "month" | "months" | "monthly" => 43_200,
        _ => return None,
    };
    count.checked_mul(minutes)
}

fn slug(label: &str) -> String {
    let mut slug = String::new();
    for character in label.chars().flat_map(char::to_lowercase) {
        if character.is_ascii_alphanumeric() {
            slug.push(character);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_matches('-').chars().take(48).collect()
}

impl crate::account_admission::ExitEvidence for MachinePluginStore {
    async fn confirm_unit(&self, unit: &str, cgroup: Option<&str>, stop: bool) -> Result<()> {
        self.confirm_user_systemd_unit_exited(unit, cgroup, stop)
            .await
    }
    async fn reconcile_usage(&self, account: &ProviderAccountId) -> Result<()> {
        self.reconcile_direct_usage_unit(account).await
    }
    async fn expected_unit_cgroup(&self, unit: &str) -> Result<Option<String>> {
        self.expected_user_systemd_unit_cgroup(unit).await
    }
    async fn settle_worker_exit(
        &self,
        evidence: crate::account_admission::WorkerEvidence<'_>,
    ) -> Result<()> {
        let Some(receipt) = self.account_worker_exit(evidence.key)? else {
            return Ok(());
        };
        let matches = receipt.account == evidence.account.account_id
            && receipt.binding.as_ref().is_some_and(|binding| {
                binding.provider_generation().0 == evidence.account.provider
            })
            && (evidence.launch_id == Some(receipt.launch)
                || (evidence.launch_id.is_none()
                    && evidence.containment.is_some_and(|identity| {
                        receipt.containment.as_ref() == Some(identity)
                            || (evidence.systemd
                                && receipt.launcher.as_ref() == Some(identity.owner()))
                    })));
        if !matches {
            // An unbound reservation may have the Session's earlier,
            // already settled journal. Never clear an unmatched live one.
            ensure!(receipt.tree_exited, "worker launch identity unconfirmed");
            return Ok(());
        }
        // A legacy sandboxed Provider can have a separate account cga-* unit
        // outside its worker's subtree. Confirm that exact launch's units
        // as well, even if another reaper already marked the worker exited.
        let store = self.clone();
        let key = evidence.key.clone();
        let launch = receipt.launch;
        tokio::task::spawn_blocking(move || {
            store.confirm_session_account_units_gone_for_launch(&key, launch)
        })
        .await??;
        if receipt.tree_exited {
            return Ok(());
        }
        self.record_account_worker_exit(evidence.key, &receipt.account, receipt.launch)
    }
}

impl MachinePluginStore {
    fn spawn_named_native_usage(
        &self,
        invocation: &impl DirectUsageAdmission,
        cmd: &mut tokio::process::Command,
        unit_guard: &mut UsageUnitGuard,
        launcher_containment: Option<&crate::cgroup::Containment>,
        cancel_rx: &tokio::sync::watch::Receiver<u64>,
    ) -> Result<tokio::process::Child> {
        let account_id = invocation.account_id();
        // Serialize cancel check, fence check, durable usage-unit + launcher
        // recording, and synchronous spawn under `auth_candidates` (R2-H2/M2, R3-H4).
        let unit_binding = unit_guard
            .unit_binding()
            .map(|(unit, cgroup)| (unit.to_owned(), cgroup.map(str::to_owned)));
        let mut spawn = || -> Result<tokio::process::Child> {
            let _guard = self.auth_candidates.lock();
            ensure!(
                !cancel_rx.has_changed().unwrap_or(true),
                "native_usage_busy"
            );
            self.ensure_named_account_not_fenced(account_id, invocation.provider_id())
                .context("native_usage_busy")?;
            invocation.remaining()?;
            if let Some((unit, cgroup)) = unit_guard.unit_binding() {
                self.record_direct_usage_unit_locked(
                    account_id,
                    unit,
                    cgroup,
                    launcher_containment.map(crate::cgroup::Containment::identity),
                )
                .context("native_usage_collector_unavailable")?;
            }
            let Ok(child) = cmd.spawn() else {
                if unit_guard.unit_name().is_some() {
                    let _ = self.clear_direct_usage_unit_locked(account_id);
                    unit_guard.disarm();
                }
                if crate::account_admission::current().is_some() {
                    bail!("containment_unavailable");
                }
                bail!("native_usage_collector_unavailable");
            };
            Ok(child)
        };
        if let Some(lease) = crate::account_admission::current() {
            let identity = launcher_containment
                .context("containment_unavailable")?
                .identity();
            lease.spawn_bound(
                identity,
                unit_binding
                    .as_ref()
                    .map(|(unit, cgroup)| (unit.as_str(), cgroup.as_deref())),
                None,
                spawn,
            )
        } else {
            spawn()
        }
    }
}

impl MachinePluginStore {
    /// Sidecars may have their own Provider scope in a portable account.
    /// Claim every marked participant before dispatching any of their trees.
    pub(in crate::machine_plugins) fn reserve_usage_sidecar_accounts<'a>(
        &self,
        protocol: u16,
        providers: impl Iterator<Item = &'a str>,
        primary: Option<&crate::account_admission::Lease>,
    ) -> Result<std::collections::HashMap<String, crate::account_admission::Lease>> {
        let mut result = std::collections::HashMap::new();
        for provider in providers.collect::<std::collections::BTreeSet<_>>() {
            if primary.is_some_and(|lease| lease.owns_account(provider, &self.account_id)) {
                continue;
            }
            if let Some(lease) = self.admissions.reserve_for_protocol(
                protocol,
                provider,
                &self.account_id,
                crate::machine_protocol::account_admission::HolderKind::Usage,
                &uuid::Uuid::new_v4().to_string(),
            )? {
                result.insert(provider.to_owned(), lease);
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_sharing_one_quota_become_one_row() {
        let quota = json!({"groups": [
            {"name": "Gemini Pro", "buckets": [
                {"name": "Gemini 3 Pro (High)", "remaining_fraction": 0.8, "reset_at": 1_795_179_600},
                {"name": "Gemini 3 Pro (Low)", "remaining_fraction": 0.8, "reset_at": 1_795_179_600},
            ]},
            {"name": "Gemini Flash", "buckets": [
                {"name": "Gemini 3 Flash", "remaining_fraction": 1.0},
                {"name": "Gemini 3 Flash Unstarted", "remaining_fraction": 1.0, "reset_at": 0},
                {"name": "Gemini 2.5 Flash Lite", "disabled": true, "remaining_fraction": 0.0},
                {"name": "Unknown", "window": "5h"},
            ]},
        ]});
        assert_eq!(
            rate_limits(&quota),
            json!({"rateLimitsByLimitId": {
                "0000-gemini-pro": {"limitName": "Gemini Pro",
                    "primary": {"usedPercent": 20.0, "resetsAt": 1_795_179_600}},
                "0100-gemini-flash": {"limitName": "Gemini Flash", "primary": {"usedPercent": 0.0}},
            }})
        );
    }

    #[test]
    fn distinct_quotas_of_a_family_keep_their_names_or_windows() {
        let quota = json!({"groups": [
            {"name": "Claude", "buckets": [
                {"name": "Claude Sonnet", "remaining_fraction": 0.5},
                {"name": "Claude Opus", "remaining_fraction": 0.0, "reset_at": 10},
                {"name": "Claude Opus Thinking", "remaining_fraction": 0.0, "reset_at": 10},
            ]},
            {"name": "Gemini Pro", "buckets": [
                {"name": "Pro 5h", "window": "5 hours", "remaining_fraction": 0.333_33},
                {"name": "Pro weekly", "window": "Weekly", "remaining_fraction": 0.9},
            ]},
        ]});
        let limits = rate_limits(&quota)["rateLimitsByLimitId"].clone();
        let names: Vec<(&str, &str)> = limits
            .as_object()
            .unwrap()
            .iter()
            .map(|(id, limit)| (id.as_str(), limit["limitName"].as_str().unwrap()))
            .collect();
        assert_eq!(
            names,
            [
                ("0000-claude-sonnet", "Claude Sonnet"),
                ("0001-claude-opus-1", "Claude Opus +1"),
                ("0100-gemini-pro", "Gemini Pro"),
                ("0101-gemini-pro", "Gemini Pro"),
            ]
        );
        assert_eq!(
            limits["0001-claude-opus-1"]["primary"]["usedPercent"],
            100.0
        );
        assert_eq!(limits["0100-gemini-pro"]["primary"]["usedPercent"], 66.7);
        assert_eq!(
            limits["0100-gemini-pro"]["primary"]["windowDurationMins"],
            300
        );
        assert_eq!(
            limits["0101-gemini-pro"]["primary"]["windowDurationMins"],
            10_080
        );
        assert_eq!(rate_limits(&json!({})), json!({"rateLimitsByLimitId": {}}));
    }

    #[test]
    fn windows_parse_only_known_periods() {
        for (text, minutes) in [
            ("5h", Some(300)),
            ("5 hours", Some(300)),
            ("5-hour", Some(300)),
            ("daily", Some(1440)),
            ("Weekly", Some(10_080)),
            ("30m", Some(30)),
            ("monthly", Some(43_200)),
            ("0h", None),
            ("rolling", None),
            ("", None),
        ] {
            assert_eq!(window_minutes(text), minutes, "{text}");
        }
    }

    #[test]
    fn direct_antigravity_usage_interprets_quota_auth_and_location() {
        let ok = serde_json::json!({
            "status": "SUCCESS",
            "num_turns": 0,
            "command": {
                "name": "/usage",
                "data": {
                    "groups": [{
                        "name": "Gemini Pro",
                        "buckets": [{
                            "name": "Gemini 4 Neon",
                            "window": "5h",
                            "remaining_fraction": 0.75,
                            "reset_time": "2026-11-28T15:00:00Z",
                        }]
                    }]
                }
            }
        });
        let DirectUsageOutcome::Available(quota) =
            interpret_antigravity_usage(Some(0), format!("banner\n{ok}\n").as_bytes()).unwrap()
        else {
            panic!("expected available quota");
        };
        let limits = rate_limits(&quota);
        assert_eq!(
            limits["rateLimitsByLimitId"]["0000-gemini-pro"]["primary"]["usedPercent"],
            25.0
        );
        assert_eq!(
            limits["rateLimitsByLimitId"]["0000-gemini-pro"]["primary"]["windowDurationMins"],
            300
        );
        let auth = serde_json::json!({"status": "ERROR", "error": "Please log in again"});
        assert_eq!(
            interpret_antigravity_usage(Some(1), auth.to_string().as_bytes()).unwrap(),
            DirectUsageOutcome::AuthenticationRequired
        );
        let loc = serde_json::json!({"status": "ERROR", "error": "Unsupported location"});
        assert_eq!(
            interpret_antigravity_usage(Some(1), loc.to_string().as_bytes()).unwrap(),
            DirectUsageOutcome::LocationUnsupported
        );
        for (error, outcome) in [
            ("HTTP 401", DirectUsageOutcome::AuthenticationRequired),
            ("HTTP 403", DirectUsageOutcome::AuthenticationRequired),
            ("HTTP 429", DirectUsageOutcome::Throttled),
            ("Rate limited", DirectUsageOutcome::Throttled),
        ] {
            let raw = serde_json::json!({"status":"ERROR","error":error}).to_string();
            assert_eq!(
                interpret_antigravity_usage(Some(1), raw.as_bytes()).unwrap(),
                outcome
            );
        }
        assert!(interpret_antigravity_usage(Some(0), b"{}").is_err());
    }

    #[tokio::test]
    async fn cancel_and_drain_native_usage_terminates_in_flight_direct_collector() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(dir.path());
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let script = dir.path().join("slow-agy-proxy");
        fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();

        let profile = crate::provider_account::NativeProfileReceipt {
            account_id: account.clone(),
            provider_id: "antigravity".into(),
            request_id: "login-1".into(),
            generation: 1,
            method: "google-oauth".into(),
            provider_version: "0.2.44".into(),
            generation_digest: "sha256:4e4bf3eb".into(),
            auth_contract_fingerprint: "fp".into(),
            identity: crate::provider_account::NativeIdentity {
                authority: "antigravity".into(),
                subject: account.as_str().to_owned(),
                tenant: None,
            },
        };
        let connected = Arc::new(AtomicBool::new(true));
        let invocation = Invocation::new(profile, connected);
        let obs = store
            .native_observations
            .account(&account)
            .lock_owned()
            .await;
        let cancel_tx = store.native_observations.cancel_channel(&account);
        let cancel_rx = cancel_tx.subscribe();
        let store_bg = store.clone();
        let home_bg = home.clone();
        let script_bg = script.clone();
        // H12: Production admission must fail closed without Linux ipv4_only_v1 containment.
        let mut no_life = None;
        let refused = store
            .collect_named_native_usage(
                &invocation,
                &script,
                &["--cowboy-usage".to_owned()],
                &home,
                None,
                &obs,
                &mut no_life,
                false,
                cancel_tx.clone(),
                cancel_tx.subscribe(),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("native_usage_collector_unavailable"),
            "{refused}"
        );

        let collector = tokio::spawn(async move {
            let obs = obs;
            let mut cmd = tokio::process::Command::new(&script_bg);
            cmd.arg("--cowboy-usage").current_dir(&home_bg);
            let mut life = None;
            store_bg
                .run_named_native_usage_command(
                    &invocation,
                    cmd,
                    UsageUnitGuard::new(None),
                    &obs,
                    &mut life,
                    false,
                    cancel_tx,
                    cancel_rx,
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        // Stop fence cancels & waits until the collector exits and releases its slot.
        store.cancel_and_drain_native_usage(&account).await.unwrap();
        let err = collector.await.unwrap().unwrap_err().to_string();
        assert!(err.contains("native_usage_busy"), "{err}");
        // Slot is now free for removal quiescence.
        assert!(store.try_lock_native_usage(&account).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn direct_named_native_usage_unsets_proxy_environment() {
        const USAGE: &str = "--cowboy-usage";
        let home = tempfile::tempdir().unwrap();
        let (cmd, mut guard) = crate::machine_floor::with_profile(|| {
            direct_named_native_usage_command(
                "antigravity",
                Path::new("/fixture/cli"),
                &[USAGE.to_owned()],
                home.path(),
                Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1),
            )
        })
        .unwrap();
        guard.disarm();
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args[args.len() - 6..],
            [
                "/matrix-warp-enter",
                "--proxy-socket",
                "/proxy.sock",
                "--",
                "/fixture/cli",
                USAGE
            ]
        );
        assert!(args.iter().any(|arg| {
            arg.starts_with("--property=UnsetEnvironment=")
                && arg.contains("HTTPS_PROXY")
                && arg.contains("ANTHROPIC_BASE_URL")
        }));
        assert!(!args.iter().any(|arg| {
            arg.starts_with("--setenv=HTTP_PROXY=")
                || arg.starts_with("--setenv=HTTPS_PROXY=")
                || arg.starts_with("--setenv=ALL_PROXY=")
                || arg.starts_with("--setenv=http_proxy=")
                || arg.starts_with("--setenv=https_proxy=")
        }));
    }
}
