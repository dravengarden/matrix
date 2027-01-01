//! A durable account fence, separate from disposable login and usage homes.
//! Only Start may launch the native client. Collect never runs a program.
use super::*;
use crate::machine_protocol::MachineEvent;
use std::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn sync(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}
fn mark(root: &Path, key: &str, value: &str) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(root.join(key))?;
    f.write_all(value.as_bytes())?;
    f.sync_all()?;
    sync(root)
}
fn fence(root: &Path, generation: u64, operation: &str) -> Result<()> {
    let expected = format!("{generation}-{operation}");
    if !root.try_exists()? {
        let dir = root.parent().context("missing account")?;
        let temp = dir.join(format!("prepare-{:032x}", rand::random::<u128>()));
        fs::DirBuilder::new().mode(0o700).create(&temp)?;
        mark(&temp, "claim", &expected)?;
        fs::rename(temp, root)?;
        sync(dir)?;
    }
    ensure!(
        root.symlink_metadata()?.is_dir() && fs::read_to_string(root.join("claim"))? == expected,
        "different reservation"
    );
    Ok(())
}
fn release(root: &Path, operation: Option<&str>, generation: u64) -> Result<()> {
    let retired = root.with_extension("retired");
    if retired.try_exists()? {
        fs::remove_dir_all(&retired)?;
    }
    if !root.try_exists()? {
        return Ok(());
    }
    let text = fs::read_to_string(root.join("claim"))?;
    let (old, id) = text.split_once('-').context("bad reservation")?;
    let old = old.parse::<u64>()?;
    if let Some(op) = operation {
        ensure!(
            id == op && old == generation && !root.join("spent").try_exists()?,
            "cannot release"
        );
    } else if generation <= old {
        return Ok(());
    }
    // A crash during deletion can only damage the retired copy.
    let parent = root.parent().context("no parent")?;
    fs::rename(root, &retired)?;
    sync(parent)?;
    fs::remove_dir_all(&retired)?;
    sync(parent)
}

impl MachinePluginStore {
    fn idle_root(&self) -> PathBuf {
        self.auth_provider_root("codex").join("idle-renewal")
    }
    pub(super) fn idle_locked(&self) -> Result<bool> {
        let root = self.idle_root();
        // A legacy Machine may have applied a newer sign-in while downgraded.
        if (root.try_exists()? || root.with_extension("retired").try_exists()?)
            && let Some(envelope) = self.latest_auth_envelope("codex")?
        {
            release(&root, None, envelope.auth_generation)?;
        }
        Ok(root.try_exists()?)
    }
    pub(crate) fn idle_applied(&self, generation: u64) -> Result<()> {
        let _guard = self.auth_candidates.lock();
        release(&self.idle_root(), None, generation)
    }
    pub(crate) async fn idle_operation(
        &self,
        command: &crate::machine_protocol::MachineCommand,
        view: &crate::machine_broker::DurableStateView,
    ) -> Result<Option<MachineEvent>> {
        let crate::machine_protocol::MachineCommand::IdleRenewal {
            account_id,
            generation,
            operation,
            phase,
            expires_ms,
            ..
        } = command
        else {
            anyhow::bail!("wrong command")
        };
        ensure!(
            account_id == &self.account_id
                && !account_id.is_default()
                && operation.len() == 32
                && operation.bytes().all(|b| b.is_ascii_hexdigit())
                && *generation > 0,
            "invalid reservation"
        );
        let _held = self.native_observation_guard().await;
        let root = self.idle_root();
        ensure!(
            phase == "collect" || *expires_ms >= unix_now(),
            "expired reservation"
        );
        let envelope = self
            .latest_auth_envelope("codex")?
            .context("missing replica")?;
        ensure!(
            envelope.auth_generation == *generation && envelope.action == ProviderAuthAction::Apply,
            "wrong replica"
        );
        self.check_custody(&envelope)?;
        if phase == "prepare" {
            self.prepare_provider_root("codex")?;
            {
                let _guard = self.auth_candidates.lock();
                fence(&root, *generation, operation)?;
            }
        } else if inspect_claim(&root, *generation, operation, phase)? {
            return Ok(None);
        }
        let work = prove_quiet(&root, view.account_workers_quiesced("codex", account_id)).await?;
        let (package, digest) = self.active_auth_package("codex")?.context("no package")?;
        self.floor_network(&package)?;
        let PreparedProviderAuth::Apply(baseline, _) =
            self.prepare_auth_inner(&envelope, Some(&package))?
        else {
            anyhow::bail!("no replica")
        };
        let auth = &package.manifest.authentication;
        let (pending, partial) = self.projected_refresh_bundles(&package, &baseline)?;
        ensure!(!partial && pending.is_empty(), "pending refresh");
        match phase.as_str() {
            "prepare" => return Ok(None),
            "start" => {
                let (_, path) = self.package_for_generation("codex", &digest)?;
                let payload = matching_payload(&package, &self.platform, &self.architecture)?;
                let cli = payload
                    .private_components
                    .iter()
                    .find(|c| c.command == "codex")
                    .context("missing signed Codex")?;
                let command = runtime_command(&path, &cli.command)?;
                let prepared = reserve_launch(&root, &work, operation, *expires_ms, || {
                    restore_projected_bundle(auth, &work, &baseline)?;
                    prepare_client(&command, &root, &work)
                })?;
                run(prepared, &root).await?;
            }
            "collect" => {
                confirm_idle_exit(&root, async |unit| {
                    self.confirm_user_systemd_unit_exited(&unit, None, false)
                        .await?;
                    Ok(())
                })
                .await?;
            }
            _ => anyhow::bail!("invalid phase"),
        }
        let bundle = projected_credential_bundle(auth, &work, &baseline.method_id)?;
        ensure!(bundle != baseline, "no changed answer");
        let candidate = ProviderAuthRefreshCandidate {
            provider_id: "codex".into(),
            account_id: account_id.clone(),
            expected_generation: *generation,
            provider_version: package.manifest.version.clone(),
            generation_digest: digest,
            auth_contract_fingerprint: package
                .manifest
                .compatibility
                .auth_contract_fingerprint
                .clone(),
            bundle,
        };
        self.idle_answer(candidate, operation)
    }
    fn idle_answer(
        &self,
        candidate: ProviderAuthRefreshCandidate,
        operation: &str,
    ) -> Result<Option<MachineEvent>> {
        let identity = self
            .refresh_identity(&candidate)?
            .context("missing identity")?;
        Ok(Some(MachineEvent::ProviderAuthRefreshCandidate {
            request_id: format!("idle-{operation}-result"),
            native_identity: Some(identity),
            provider_id: candidate.provider_id,
            account_id: candidate.account_id,
            expected_generation: candidate.expected_generation,
            provider_version: candidate.provider_version,
            generation_digest: candidate.generation_digest,
            auth_contract_fingerprint: candidate.auth_contract_fingerprint,
            portable_schema: candidate.bundle.portable_schema,
            auth_method: candidate.bundle.method_id,
            bundle: candidate.bundle.values,
        }))
    }
}
// Start and Collect are serialized by native_observation_guard. Persist
// revocation before reporting non-use, including across a lost report.
fn inspect_claim(root: &Path, generation: u64, operation: &str, phase: &str) -> Result<bool> {
    ensure!(
        fs::read_to_string(root.join("claim"))? == format!("{generation}-{operation}"),
        "different reservation"
    );
    let withdrawn = root.join("withdrawn").try_exists()?;
    if phase == "collect"
        && (!root.join("spent").try_exists()? || root.join("not-started").try_exists()?)
    {
        if !withdrawn {
            mark(root, "withdrawn", operation)?;
        }
        return Ok(true);
    }
    ensure!(!withdrawn, "reservation withdrawn");
    Ok(false)
}

async fn prove_quiet(root: &Path, workers: impl Future<Output = Result<()>>) -> Result<PathBuf> {
    workers.await?;
    Ok(root.join("answer"))
}

fn reserve_launch<T>(
    root: &Path,
    work: &Path,
    operation: &str,
    expires: u64,
    prepare: impl FnOnce() -> Result<T>,
) -> Result<T> {
    fs::DirBuilder::new().mode(0o700).create(work)?;
    let ready = prepare()?;
    ensure!(expires >= unix_now(), "expired reservation");
    mark(root, "spent", operation)?;
    Ok(ready)
}

async fn confirm_idle_exit(
    root: &Path,
    check: impl AsyncFnOnce(String) -> Result<()>,
) -> Result<()> {
    ensure!(root.join("spent").is_file(), "never started");
    if !root.join("exited").is_file() && root.join("unit").is_file() {
        let unit = fs::read_to_string(root.join("unit"))?;
        ensure!(!unit.is_empty(), "exit unknown");
        check(unit).await?;
    } else if !root.join("exited").is_file() {
        let pid = fs::read_to_string(root.join("pid"))?.parse::<u32>()?;
        ensure!(
            !Path::new(&format!("/proc/{pid}")).try_exists()?,
            "still running"
        );
    }
    Ok(())
}
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

type PreparedClient = (tokio::process::Command, Option<FloorUnit>);

fn prepare_client(exe: &Path, root: &Path, work: &Path) -> Result<PreparedClient> {
    let home = work.join("home");
    let mut cmd = tokio::process::Command::new(exe);
    cmd.args([
        "app-server",
        "--stdio",
        "-c",
        "features.memories=false",
        "-c",
        "analytics.enabled=false",
    ])
    .env_clear()
    .current_dir(&home)
    .env("HOME", &home)
    .env("CODEX_HOME", home.join(".codex"));
    for key in [
        "PATH",
        "LANG",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NIX_SSL_CERT_FILE",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    let unit = if crate::machine_floor::required("codex") {
        crate::machine_floor::check("codex")?;
        let name = crate::machine_floor::process::helper("codex", &mut cmd)?;
        let unit = FloorUnit::prepare(name.clone())?;
        unit.bind()?;
        mark(root, "unit", &name)?;
        Some(unit)
    } else {
        None
    };
    Ok((cmd, unit))
}

async fn run((mut cmd, unit): PreparedClient, root: &Path) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .inspect_err(|_| {
            // No child existed. If this proof cannot be saved, fail closed.
            let _ = mark(root, "not-started", "");
        })?;
    if unit.is_none() {
        mark(root, "pid", &child.id().context("missing pid")?.to_string())?;
    }
    let mut input = child.stdin.take().context("no pipe")?;
    let mut lines = BufReader::new(child.stdout.take().context("no pipe")?).lines();
    // Even a lost reply may have updated the file. Exit proof and the
    // independently checked rotation decide success, never RPC completion.
    let initialize =
        r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"matrix","version":"1"}}}"#;
    let read = concat!(
        r#"{"method":"initialized","params":{}}"#,
        "\n",
        r#"{"id":2,"method":"account/read","params":{"refreshToken":true}}"#
    );
    let _outcome = tokio::time::timeout(Duration::from_secs(55), async {
        for (id, msg) in [(1, initialize), (2, read)] {
            input.write_all(msg.as_bytes()).await?;
            input.write_all(b"\n").await?;
            loop {
                let line = lines.next_line().await?.context("client closed")?;
                let reply: serde_json::Value = serde_json::from_str(&line)?;
                if reply["id"] == id {
                    ensure!(reply.get("result").is_some(), "request refused");
                    break;
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await;
    drop(input);
    if tokio::time::timeout(Duration::from_secs(3), child.wait())
        .await
        .is_err()
    {
        child.kill().await?;
    }
    child.wait().await?;
    FloorUnit::finish_optional(unit).await?;
    mark(root, "exited", "")
}

#[test]
fn idle_renewal_preserves_spent_generation_until_ack() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("idle-renewal");
    fence(&root, 5, "first")?;
    fence(&root, 5, "first")?;
    assert!(fence(&root, 5, "second").is_err());
    release(&root, Some("first"), 5)?;
    fence(&root, 5, "second")?;
    mark(&root, "spent", "second")?;
    assert!(mark(&root, "spent", "second").is_err());
    mark(&root, "answer", "synthetic")?;
    assert!(release(&root, Some("second"), 5).is_err());
    release(&root, None, 5)?;
    assert!(root.join("answer").is_file());
    release(&root, None, 6)?;
    assert!(!root.exists());
    Ok(())
}

#[tokio::test]
async fn idle_renewal_demands_worker_exit_evidence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("idle-renewal");
    fence(&root, 5, "op")?;
    assert!(
        prove_quiet(&root, async { anyhow::bail!("worker present") })
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn idle_renewal_answer_directory_is_exclusive() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("idle-renewal");
    fence(&root, 5, "op")?;

    let work = prove_quiet(&root, async { Ok(()) }).await?;
    fs::create_dir(&work)?;
    assert!(reserve_launch(&root, &work, "op", u64::MAX, || Ok(())).is_err());
    fs::remove_dir(&work)?;
    Ok(())
}

#[tokio::test]
async fn idle_renewal_spent_is_exclusive() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("idle-renewal");
    fence(&root, 5, "op")?;
    let work = root.join("answer");
    reserve_launch(&root, &work, "op", u64::MAX, || Ok(()))?;
    assert!(root.join("spent").is_file());
    fs::remove_dir(&work)?;
    assert!(reserve_launch(&root, &work, "op", u64::MAX, || Ok(())).is_err());
    Ok(())
}

#[tokio::test]
async fn idle_renewal_collection_requires_process_exit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("idle-renewal");
    fence(&root, 5, "op")?;
    mark(&root, "spent", "op")?;
    mark(&root, "pid", &std::process::id().to_string())?;
    assert!(confirm_idle_exit(&root, async |_| Ok(())).await.is_err());
    mark(&root, "unit", "still-running")?;
    assert!(
        confirm_idle_exit(&root, async |_| anyhow::bail!("alive"))
            .await
            .is_err()
    );
    mark(&root, "exited", "")?;
    confirm_idle_exit(&root, async |_| anyhow::bail!("unused")).await?;
    Ok(())
}

#[tokio::test]
async fn idle_renewal_partial_deletion_is_repeatable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("idle-renewal");
    fence(&root, 5, "op")?;
    mark(&root, "spent", "op")?;
    let retired = root.with_extension("retired");
    fs::rename(&root, &retired)?;
    fs::remove_file(retired.join("claim"))?;
    release(&root, None, 6)?;
    release(&root, None, 6)?;
    assert!(!retired.exists() && !root.exists());
    Ok(())
}

#[test]
fn idle_renewal_unused_receipt_survives_a_cut_and_excludes_late_start() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("idle-renewal");
    fence(&root, 5, "op")?;
    assert!(inspect_claim(&root, 5, "op", "collect")?);
    assert!(inspect_claim(&root, 5, "op", "collect")?);
    assert!(inspect_claim(&root, 5, "op", "start").is_err());
    release(&root, None, 6)?;
    assert!(inspect_claim(&root, 5, "op", "start").is_err());
    Ok(())
}

#[test]
fn idle_renewal_failed_setup_does_not_spend() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("idle-renewal");
    fence(&root, 5, "op")?;
    assert!(
        reserve_launch::<()>(
            &root,
            &root.join("answer"),
            "op",
            u64::MAX,
            || anyhow::bail!("no floor")
        )
        .is_err()
    );
    assert!(inspect_claim(&root, 5, "op", "collect")?);
    Ok(())
}
