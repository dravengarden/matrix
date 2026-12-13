//! Retire Machine-local auth projections under the launch and lifecycle locks.
use super::*;
use crate::generation_retention::{AuthOutcome, NamedAccountAuthOutcome, NamedAccountAuthRequest};
use crate::machine_protocol::account_admission::HolderKind;

const AUTH_GENERATION_GRACE: Duration = Duration::from_hours(24);

impl MachinePluginStore {
    /// Keep the default-account adapter and its outcome unchanged.
    pub async fn retire_auth_generations(
        &self,
        provider_id: &str,
        referenced: &BTreeSet<u64>,
    ) -> Result<AuthOutcome> {
        self.retire_auth_generations_after(provider_id, referenced, AUTH_GENERATION_GRACE)
            .await
    }

    pub(in crate::machine_plugins) async fn retire_auth_generations_after(
        &self,
        provider_id: &str,
        referenced: &BTreeSet<u64>,
        grace: Duration,
    ) -> Result<AuthOutcome> {
        ensure!(
            self.account_id.is_default(),
            "default-account credential retention required"
        );
        let lifecycle = self.lock_lifecycle_owned().await;
        validate_plugin_id(provider_id)?;
        let store = self.clone();
        let pid = provider_id.to_owned();
        let referenced = referenced.clone();
        tokio::task::spawn_blocking(move || {
            let _lifecycle = lifecycle;
            let _auth = store.auth_candidates.lock();
            store.retire_auth_projections_locked(&pid, referenced, grace)
        })
        .await
        .context("credential generation retention task failed")?
    }

    /// A named-account retention pass does not create an account or Provider
    /// directory. Hold account operation and observation gates in the same
    /// order as logout, usage and replica application, then fence launch
    /// journal writes and native profile mutations with `auth_candidates`.
    pub async fn retire_named_auth_generations(
        &self,
        request: NamedAccountAuthRequest,
    ) -> Result<NamedAccountAuthOutcome> {
        self.retire_named_auth_generations_after(request, AUTH_GENERATION_GRACE)
            .await
    }

    pub(in crate::machine_plugins) async fn retire_named_auth_generations_after(
        &self,
        request: NamedAccountAuthRequest,
        grace: Duration,
    ) -> Result<NamedAccountAuthOutcome> {
        ensure!(
            self.account_id.is_default() && request.is_valid(),
            "invalid named-account retention scope"
        );
        validate_plugin_id(&request.provider_id)?;
        let mut scoped = self.clone();
        scoped.account_id = request.account_id.clone();
        scoped.auth_root = self
            .auth_base
            .join("accounts")
            .join(request.account_id.as_str());
        let account_gate = self.lock_account_fence_gate(&request.account_id).await;
        let observation = scoped.native_observation_guard().await;
        let lifecycle = self.lock_lifecycle_owned().await;
        tokio::task::spawn_blocking(move || {
            let (_account, _observation, _lifecycle) = (account_gate, observation, lifecycle);
            let _auth = scoped.auth_candidates.lock();
            scoped.retire_named_auth_generations_locked(request, grace)
        })
        .await
        .context("named-account credential generation retention task failed")?
    }

    fn retire_named_auth_generations_locked(
        &self,
        request: NamedAccountAuthRequest,
        grace: Duration,
    ) -> Result<NamedAccountAuthOutcome> {
        let provider = &request.provider_id;
        let mut outcome = NamedAccountAuthOutcome {
            provider_id: provider.clone(),
            account_id: self.account_id.clone(),
            retired: Vec::new(),
            retained: Vec::new(),
            native_retired: Vec::new(),
            native_retained: Vec::new(),
            freed_bytes: 0,
        };
        crate::machine_plugins::backend_roots::ensure_legacy_maintenance(
            &self.auth_root,
            provider,
        )?;
        let provider_root = self.auth_provider_root(provider);
        for directory in [
            self.auth_base.clone(),
            self.auth_base.join("accounts"),
            self.auth_root.clone(),
            self.auth_root.join("providers"),
            provider_root,
        ] {
            if !directory_exists(&directory)? {
                return Ok(outcome);
            }
        }
        self.operations.ensure_unfenced(provider)?;
        self.ensure_no_native_purge_active(&self.account_id)?;
        self.ensure_account_not_fenced(provider)?;
        if self
            .admissions
            .query(provider, &self.account_id)?
            .is_some_and(|holder| holder.busy.holder_kind != HolderKind::Worker)
        {
            return Ok(outcome);
        }
        let native_busy = self.native_auth_retention_busy(provider)?;
        let mut keep = request.referenced;
        // The broker snapshot can precede a new launch or a reconnect, and
        // a surviving detached worker may not yet appear in the broker. The
        // durable journal is re-read under the same lock as spawn/gate release.
        let scan = self.account_worker_exits_scan_locked(&self.account_id, provider)?;
        ensure!(
            scan.errors.is_empty(),
            "named worker generation pins are unreadable"
        );
        for exit in scan.exits {
            let key = exit.key();
            if self.current_agent_key(&exit.session)? != key {
                keep.extend(self.retained_agent_auth_pins(&key)?);
                continue;
            }
            if exit.tree_exited {
                continue;
            }
            let (account, binding, donor) = self
                .durable_active_worker_binding(&key)?
                .context("active worker binding disappeared")?;
            let (bound_provider, generation) =
                binding.context("active worker has no generation binding")?;
            ensure!(
                account == self.account_id && bound_provider == *provider,
                "active worker binding scope mismatch"
            );
            keep.insert(generation);
            keep.extend(donor);
        }
        let projections = self.retire_auth_projections_locked(provider, keep.clone(), grace)?;
        outcome.retired = projections.retired;
        outcome.retained = projections.retained;
        outcome.freed_bytes = projections.freed_bytes;
        // An unresolved historical native reservation must not retain an
        // unrelated, fully reconciled portable lineage forever.
        if !native_busy {
            self.retire_native_auth_generations_locked(
                provider,
                request.native,
                &keep,
                grace,
                &mut outcome,
            )?;
        }
        Ok(outcome)
    }

    /// Keep current and reconciled generations, the two newest of each tree,
    /// recent projections, and live process homes. An invalid current link
    /// is not evidence that any projection can be removed.
    fn retire_auth_projections_locked(
        &self,
        provider_id: &str,
        mut keep: BTreeSet<u64>,
        grace: Duration,
    ) -> Result<AuthOutcome> {
        self.operations.ensure_unfenced(provider_id)?;
        let mut outcome = AuthOutcome {
            provider_id: provider_id.to_owned(),
            ..AuthOutcome::default()
        };
        let root = self.auth_provider_root(provider_id);
        let runtime_root = root.join("runtime");
        let materialized_root = root.join("materialized");
        for directory in [&root, &runtime_root, &materialized_root] {
            if !directory_exists(directory)? {
                return Ok(outcome);
            }
        }
        let Some(runtime_current) = current_generation(&runtime_root)? else {
            return Ok(outcome);
        };
        let Some(materialized_current) = current_generation(&materialized_root)? else {
            return Ok(outcome);
        };
        keep.extend([runtime_current, materialized_current]);
        if let Some(envelope) = self.latest_auth_envelope(provider_id)? {
            keep.insert(envelope.auth_generation);
        }
        keep.extend(self.reconciled_auth_generation(provider_id)?);
        let runtime = runtime_root.join("generations");
        let materialized = materialized_root.join("generations");
        let now = SystemTime::now();
        let mut candidates = BTreeSet::new();
        for directory in [&runtime, &materialized] {
            let generations =
                collect_auth_generations(directory, &mut keep, grace, now, &mut outcome)?;
            keep.extend(generations.iter().rev().take(2).copied());
            candidates.extend(generations);
        }
        keep.extend(live_auth_homes(&runtime));
        keep.extend(live_auth_homes(&materialized));
        for generation in candidates {
            if keep.contains(&generation) {
                outcome.retained.push(generation);
                continue;
            }
            // Runtime first: a materialization without its runtime copy is
            // a valid immutable source, never the reverse.
            for directory in [&runtime, &materialized] {
                let path = directory.join(generation.to_string());
                if directory_exists(&path)? {
                    let tombstone = rename_to_unique_tombstone(directory, &generation.to_string())?;
                    fs::File::open(directory)?.sync_all()?;
                    remove_auth_tombstone(directory, &tombstone, &mut outcome.freed_bytes)?;
                }
            }
            outcome.retired.push(generation);
        }
        Ok(outcome)
    }
}

/// Refuse a linked or non-directory path rather than traversing it for GC.
pub(in crate::machine_plugins) fn directory_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        result => {
            ensure!(
                result?.is_dir(),
                "invalid auth generation directory {}",
                path.display()
            );
            Ok(true)
        }
    }
}

pub(in crate::machine_plugins) fn numeric_generation(name: &str) -> Option<u64> {
    name.parse::<u64>()
        .ok()
        .filter(|generation| *generation > 0 && generation.to_string() == name)
}

pub(in crate::machine_plugins) fn current_generation(root: &Path) -> Result<Option<u64>> {
    if !directory_exists(&root.join("generations"))? {
        return Ok(None);
    }
    let target = match fs::read_link(root.join("current")) {
        Ok(target) => target,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidInput
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let Some(generation) = target
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(numeric_generation)
    else {
        return Ok(None);
    };
    if target != Path::new("generations").join(generation.to_string())
        || !directory_exists(&root.join(&target))?
    {
        return Ok(None);
    }
    Ok(Some(generation))
}

pub(in crate::machine_plugins) fn auth_generation_recent(
    metadata: &fs::Metadata,
    now: SystemTime,
    grace: Duration,
) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let changed_at = SystemTime::UNIX_EPOCH
        + Duration::from_secs(u64::try_from(metadata.ctime()).unwrap_or_default());
    let changed = metadata.modified().unwrap_or(now).max(changed_at);
    now.duration_since(changed).unwrap_or_default() < grace
}

pub(in crate::machine_plugins) fn numeric_tombstone(name: &str) -> Option<u64> {
    let rest = name.strip_prefix(RETIRED_GENERATION_PREFIX)?;
    if let Some(generation) = numeric_generation(rest) {
        return Some(generation);
    }
    let (generation, suffix) = rest.split_once('-')?;
    let (pid, seq) = suffix.split_once('-')?;
    if pid.is_empty()
        || seq.is_empty()
        || !pid
            .bytes()
            .chain(seq.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    numeric_generation(generation)
}

fn collect_auth_generations(
    directory: &Path,
    keep: &mut BTreeSet<u64>,
    grace: Duration,
    now: SystemTime,
    outcome: &mut AuthOutcome,
) -> Result<BTreeSet<u64>> {
    let mut generations = BTreeSet::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(RETIRED_GENERATION_PREFIX) {
            ensure!(
                numeric_tombstone(&name).is_some(),
                "invalid retired credential generation"
            );
            remove_auth_tombstone(directory, &entry.path(), &mut outcome.freed_bytes)?;
            continue;
        }
        let Some(generation) = numeric_generation(&name) else {
            continue;
        };
        ensure!(entry.file_type()?.is_dir(), "invalid credential generation");
        if auth_generation_recent(&entry.metadata()?, now, grace) {
            keep.insert(generation);
        }
        generations.insert(generation);
    }
    Ok(generations)
}

pub(in crate::machine_plugins) fn remove_auth_tombstone(
    directory: &Path,
    tombstone: &Path,
    freed: &mut u64,
) -> Result<()> {
    let bytes = tree_bytes(tombstone);
    remove_projection::remove(tombstone)
        .with_context(|| format!("removing {}", tombstone.display()))?;
    fs::File::open(directory)?.sync_all()?;
    *freed = freed.saturating_add(bytes);
    Ok(())
}

/// Runtime credential generations a live same-user process uses as `HOME` or
/// works inside. Unreadable processes are skipped: Workers this Machine
/// launched are kept through the resident set the caller supplies.
pub(in crate::machine_plugins) fn live_auth_homes(runtime_generations: &Path) -> BTreeSet<u64> {
    live_auth_entries(runtime_generations)
        .iter()
        .filter_map(|name| numeric_generation(name))
        .collect()
}

pub(in crate::machine_plugins) fn live_auth_entries(root: &Path) -> BTreeSet<String> {
    let mut live = BTreeSet::new();
    let Ok(processes) = fs::read_dir("/proc") else {
        return live;
    };
    let canonical = root.canonicalize().ok();
    let generation_of = |path: &Path| {
        path.strip_prefix(root)
            .ok()
            .or_else(|| {
                canonical
                    .as_ref()
                    .and_then(|root| path.strip_prefix(root).ok())
            })
            .and_then(|relative| relative.components().next())
            .and_then(|first| first.as_os_str().to_str())
            .map(str::to_owned)
    };
    for process in processes.flatten() {
        let path = process.path();
        if !process
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|byte| byte.is_ascii_digit())
        {
            continue;
        }
        if let Ok(cwd) = fs::read_link(path.join("cwd")) {
            live.extend(generation_of(&cwd));
        }
        if let Ok(environment) = fs::read(path.join("environ")) {
            for entry in environment.split(|byte| *byte == 0) {
                if let Some(home) = entry.strip_prefix(b"HOME=") {
                    let home = Path::new(
                        <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(home),
                    );
                    live.extend(generation_of(home));
                }
            }
        }
    }
    live
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generation_retention::NativeAuthRetention;
    use crate::provider_account::ProviderAccountId;

    fn account() -> ProviderAccountId {
        uuid::Uuid::new_v4().to_string().parse().unwrap()
    }

    fn request(
        account_id: ProviderAccountId,
        referenced: BTreeSet<u64>,
    ) -> NamedAccountAuthRequest {
        NamedAccountAuthRequest {
            account_id,
            provider_id: "grok".into(),
            referenced,
            native: NativeAuthRetention::KeepAll,
        }
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)] // Verify each distinct pin and both unrelated account trees.
    async fn retire_auth_named_keeps_scope_current_reconciled_referenced_grace_and_live() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let selected = account();
        let scoped = store.for_account(&selected).unwrap();
        let other = store.for_account(&account()).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../../../plugins/grok/provider.json"))
                .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".into(),
            values: BTreeMap::from([(
                "auth_json".into(),
                base64::engine::general_purpose::STANDARD
                    .encode(br#"{"account":{"key":"fixture"}}"#),
            )]),
        };
        for generation in 1..=10 {
            scoped
                .materialize_bundle(&package, generation, &bundle)
                .unwrap();
            // An identical generation number in a different lineage must
            // never grant or lose retention through this selected account.
            other
                .materialize_bundle(&package, generation, &bundle)
                .unwrap();
            store
                .materialize_bundle(&package, generation, &bundle)
                .unwrap();
        }
        let provider = scoped.auth_provider_root("grok");
        let runtime = provider.join("runtime/generations");
        let materialized = provider.join("materialized/generations");
        activate_link(&provider.join("materialized"), "8").unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("signer"))
                .unwrap();
        let envelope_at = |generation| {
            super::super::super::tests::seal_auth_for_test(
                &scoped, &package, &signer, generation, &bundle,
            )
        };
        atomic_write(
            &provider.join("replica-current.json"),
            &serde_json::to_vec(&envelope_at(4)).unwrap(),
            0o600,
        )
        .unwrap();
        scoped.write_reconciled_envelope(&envelope_at(3)).unwrap();
        fs::create_dir(runtime.join(".retired-99")).unwrap();
        fs::write(runtime.join(".retired-99/data"), b"fixture").unwrap();

        let req = request(selected, BTreeSet::from([2]));
        let grace = store
            .retire_named_auth_generations(req.clone())
            .await
            .unwrap();
        assert!(grace.retired.is_empty());
        assert!(!runtime.join(".retired-99").exists());

        let mut holder = std::process::Command::new("sleep")
            .arg("30")
            .env("HOME", runtime.join("5/home"))
            .spawn()
            .unwrap();
        let result = store
            .retire_named_auth_generations_after(req, Duration::ZERO)
            .await;
        holder.kill().unwrap();
        holder.wait().unwrap();
        let result = result.unwrap();
        assert_eq!(result.retired, vec![6, 7]);
        assert_eq!(result.retained, vec![1, 2, 3, 4, 5, 8, 9, 10]);
        assert!(result.freed_bytes > 0);
        for generation in [6, 7] {
            assert!(!runtime.join(generation.to_string()).exists());
            assert!(!materialized.join(generation.to_string()).exists());
            for unrelated in [&store, &other] {
                assert!(
                    unrelated
                        .auth_provider_root("grok")
                        .join(format!("runtime/generations/{generation}"))
                        .is_dir()
                );
            }
        }
        assert_eq!(
            projected_credential_bundle(
                &package.manifest.authentication,
                &runtime.join("2"),
                &bundle.method_id
            )
            .unwrap(),
            bundle,
        );
        assert_eq!(
            read_link_name(&provider.join("runtime/current")).as_deref(),
            Some("1")
        );
    }

    #[tokio::test]
    async fn retire_auth_named_keeps_retired_agent_journal_pins() {
        use crate::machine_protocol::session_agents::{
            AdvanceReceipt, AgentRef, ExitProof, Journal,
        };
        use crate::provider_account::SessionAgentKey;
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let selected = account();
        let scoped = store.for_account(&selected).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../../../plugins/grok/provider.json"))
                .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".into(),
            values: BTreeMap::from([(
                "auth_json".into(),
                base64::engine::general_purpose::STANDARD
                    .encode(br#"{"account":{"key":"fixture"}}"#),
            )]),
        };
        for generation in 1..=6 {
            scoped
                .materialize_bundle(&package, generation, &bundle)
                .unwrap();
        }
        let launch: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"retired", "provider":"grok", "provider_account_id":selected,
            "provider_version":"fixture", "provider_generation_digest":"fixture", "provider_auth_generation":3,
            "cwd":"/fixture", "generation":"worker"
        })).unwrap();
        let receipt = store.begin_bound_account_worker(&launch).unwrap();
        let key = SessionAgentKey::new("retired", 1);
        store
            .record_account_worker_exit(&key, &selected, receipt)
            .unwrap();
        let to = AgentRef {
            agent_no: 2,
            provider: "codex".into(),
            provider_account_id: ProviderAccountId::default(),
        };
        let mut journal = Journal::empty("retired".into());
        journal.current = Some(to.clone());
        journal.last = Some(AdvanceReceipt {
            operation_id: "op".into(),
            from: AgentRef {
                agent_no: 1,
                provider: "grok".into(),
                provider_account_id: selected.clone(),
            },
            to,
            from_exit: ExitProof {
                tree_exited: true,
                stops_settled: true,
                admission_released: true,
            },
        });
        store.persist_session_agent_journal(&key, &journal).unwrap();
        let outcome = store
            .retire_named_auth_generations_after(request(selected, BTreeSet::new()), Duration::ZERO)
            .await
            .unwrap();
        assert!(outcome.retained.contains(&3));
        assert!(
            scoped
                .auth_provider_root("grok")
                .join("runtime/generations/3")
                .is_dir()
        );
    }

    #[tokio::test]
    async fn retire_auth_named_does_not_create_or_follow_an_account_path() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let absent = account();
        assert!(
            store
                .retire_named_auth_generations(request(absent.clone(), BTreeSet::new()))
                .await
                .unwrap()
                .retired
                .is_empty()
        );
        assert!(
            !store
                .auth_base
                .join("accounts")
                .join(absent.as_str())
                .exists()
        );

        let scoped = store.for_account(&absent).unwrap();
        let outside = root.path().join("external");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), b"example").unwrap();
        symlink(&outside, scoped.auth_provider_root("grok")).unwrap();
        assert!(
            store
                .retire_named_auth_generations(request(absent, BTreeSet::new()))
                .await
                .is_err()
        );
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"example");
    }
}
