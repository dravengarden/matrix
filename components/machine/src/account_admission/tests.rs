use super::*;
use crate::machine_plugins::MachinePluginStore;
use crate::machine_protocol::Platform;

struct Fixture {
    _dir: tempfile::TempDir,
    providers: MachinePluginStore,
    account: ProviderAccountId,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let providers =
            MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = "11111111-1111-4111-8111-111111111111".parse().unwrap();
        let root = providers.admissions.0.root.join("policy");
        std::fs::create_dir_all(&root).unwrap();
        let key = policy::key(&SerializedAccount::new("fixture", &account));
        std::fs::write(
            root.join(format!("{key}.json")),
            serde_json::to_vec(&serde_json::json!({
                "schema": 1, "provider": "fixture", "account_id": account, "serialized": true
            }))
            .unwrap(),
        )
        .unwrap();
        Self {
            _dir: dir,
            providers,
            account,
        }
    }

    fn admissions(&self) -> &Admissions {
        &self.providers.admissions
    }
    fn reserve(&self, kind: HolderKind, id: &str) -> Lease {
        self.admissions()
            .reserve(
                "fixture",
                &self.account,
                kind,
                id,
                (kind == HolderKind::Worker)
                    .then(|| SessionAgentKey::new("session", 1))
                    .as_ref(),
            )
            .unwrap()
            .unwrap()
    }
    fn holder(&self) -> Holder {
        self.admissions()
            .query("fixture", &self.account)
            .unwrap()
            .unwrap()
    }
    fn key(&self) -> String {
        policy::key(&SerializedAccount::new("fixture", &self.account))
    }
    fn record(&self) -> Reservation {
        self.admissions().record(&self.key()).unwrap().unwrap()
    }
}

#[tokio::test]
async fn account_admission_simultaneous_claimants_and_concurrent_policy() {
    let f = Fixture::new();
    let admissions = f.admissions().clone();
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let claim = |id: &'static str, kind| {
        let (admissions, account, barrier) =
            (admissions.clone(), f.account.clone(), barrier.clone());
        tokio::spawn(async move {
            barrier.wait().await;
            admissions.reserve("fixture", &account, kind, id, None)
        })
    };
    let (a, b) = tokio::join!(
        claim("one", HolderKind::Usage),
        claim("two", HolderKind::Login)
    );
    let results = [a.unwrap(), b.unwrap()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let incumbent = f.holder();
    let error = results
        .iter()
        .find_map(|result| result.as_ref().err())
        .unwrap();
    assert_eq!(busy(error), Some(incumbent.busy.clone()));
    assert!(
        admissions
            .reserve(
                "other",
                &f.account,
                HolderKind::Worker,
                "three",
                Some(&SessionAgentKey::new("s", 1))
            )
            .unwrap()
            .is_none()
    );
    assert!(
        admissions
            .reserve("other", &f.account, HolderKind::Usage, "four", None)
            .unwrap()
            .is_none()
    );
    drop(results);
    assert!(admissions.query("fixture", &f.account).unwrap().is_none());
    let _next = f.reserve(HolderKind::Logout, "next");
    assert!(f.holder().fence > incumbent.fence);
}

#[tokio::test]
async fn account_admission_cancel_between_reserve_and_spawn() {
    let f = Fixture::new();
    let lease = f.reserve(HolderKind::Usage, "usage");
    let ticket = f.admissions().begin_stop(&f.holder()).unwrap();
    let marker = f._dir.path().join("ran");
    let mut command = tokio::process::Command::new("touch");
    command.arg(&marker);
    assert!(lease.spawn_collector(&mut command).is_err());
    assert!(!marker.exists());
    assert_eq!(f.holder().state, AdmissionState::Stopping);
    assert!(
        f.admissions()
            .reserve("fixture", &f.account, HolderKind::Login, "racing", None)
            .is_err()
    );
    drop(lease);
    ticket.finish(&f.providers).await.unwrap();
    assert!(
        f.admissions()
            .query("fixture", &f.account)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn account_admission_replacement_keeps_operation_and_fences_old_owner() {
    let f = Fixture::new();
    let old = f.reserve(HolderKind::Worker, "worker-lifetime");
    let incumbent = f.holder();
    let replacement = f
        .admissions()
        .replace_worker("fixture", &f.account, &SessionAgentKey::new("session", 1))
        .unwrap()
        .unwrap();
    let replacing = f.holder();
    assert_eq!(replacing.busy, incumbent.busy);
    assert!(replacing.fence > incumbent.fence && replacing.replacing);
    assert!(old.check().is_err());
    assert!(old.finish(&f.providers).await.is_err());
    drop(old);
    replacement.advance(&f.providers).await.unwrap();
    assert_eq!(f.holder().state, AdmissionState::Reserved);
    assert!(!f.holder().replacing);
    assert_eq!(f.holder().busy, incumbent.busy);
    assert!(
        f.admissions()
            .reserve("fixture", &f.account, HolderKind::Usage, "usage", None)
            .is_err()
    );
    drop(replacement);
    assert!(
        f.admissions()
            .query("fixture", &f.account)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn account_admission_abandoned_replacement_is_fenced() {
    let f = Fixture::new();
    let worker = f.reserve(HolderKind::Worker, "worker");
    let incumbent = f.holder();
    let replacement = f
        .admissions()
        .replace_worker("fixture", &f.account, &SessionAgentKey::new("session", 1))
        .unwrap()
        .unwrap();
    let replaced = f.holder();
    assert!(replaced.replacing && replaced.fence > incumbent.fence);
    // Refusing a replacement cannot erase the still-active predecessor's
    // Reserved record, even though its old dispatch fence is revoked.
    drop(replacement);
    assert_eq!(f.holder().fence, replaced.fence);
    assert!(!f.holder().replacing);
    assert!(worker.check().is_err());
    assert!(
        f.admissions()
            .reserve("fixture", &f.account, HolderKind::Usage, "busy", None)
            .is_err()
    );
    drop(worker);
    f.admissions().reconcile(&f.providers).await.unwrap();
    assert!(
        f.admissions()
            .query("fixture", &f.account)
            .unwrap()
            .is_none()
    );
    let _usage = f.reserve(HolderKind::Usage, "next");
    assert!(f.holder().fence > replaced.fence);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn account_admission_last_worker_owner_settles_fast_exit() {
    let f = Fixture::new();
    for reaper_first in [true, false] {
        let worker = f.reserve(HolderKind::Worker, "worker");
        // A bound lifetime with deterministic, positive reboot evidence.
        // Dropping a Lease alone cannot release this Spawned record.
        let mut record = f.record();
        let mut owner = crate::cgroup::ProcessOwner::current().unwrap();
        owner.boot = uuid::Uuid::new_v4();
        record.boot_id = owner.boot;
        record.state = AdmissionState::Spawned;
        record.containment = Some(ContainmentIdentity {
            owner,
            directory: PathBuf::from("/sys/fs/cgroup")
                .join(format!("agent-contained-{}", uuid::Uuid::new_v4())),
            device: 1,
            inode: 1,
            root_inode: Some(1),
        });
        f.admissions().persist(&f.key(), &record).unwrap();
        let reaper = worker.clone();
        if reaper_first {
            worker_scope(Some(worker), &f.providers, async {
                reaper.finish_worker(&f.providers).await;
                assert_eq!(f.holder().state, AdmissionState::Spawned);
            })
            .await;
        } else {
            worker_scope(Some(worker), &f.providers, async {}).await;
            assert_eq!(f.holder().state, AdmissionState::Spawned);
            reaper.finish_worker(&f.providers).await;
        }
        assert!(
            f.admissions()
                .query("fixture", &f.account)
                .unwrap()
                .is_none(),
            "last worker owner must settle without periodic reconciliation"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn account_admission_restart_each_state_and_reboot() {
    let f = Fixture::new();
    let lease = f.reserve(HolderKind::Worker, "worker");
    let mut record = f.record();
    drop(lease);
    let restarted = Admissions::new(&f._dir.path().join("provider-auth"));
    // Reservation committed, binding never committed: no provider could start.
    restarted.persist(&f.key(), &record).unwrap();
    restarted.reconcile(&f.providers).await.unwrap();
    assert!(restarted.query("fixture", &f.account).unwrap().is_none());
    // Unknown original group/view cannot be interpreted as exited.
    record.containment = Some(ContainmentIdentity {
        owner: crate::cgroup::ProcessOwner::current().unwrap(),
        directory: PathBuf::from("/sys/fs/cgroup/unavailable-fixture")
            .join(format!("agent-contained-{}", uuid::Uuid::new_v4())),
        device: 1,
        inode: 1,
        root_inode: Some(1),
    });
    for state in [AdmissionState::Spawned, AdmissionState::Stopping] {
        record.state = state;
        restarted.persist(&f.key(), &record).unwrap();
        restarted.reconcile(&f.providers).await.unwrap();
        assert_eq!(
            restarted
                .query("fixture", &f.account)
                .unwrap()
                .unwrap()
                .state,
            state
        );
        assert!(
            restarted
                .reserve("fixture", &f.account, HolderKind::Usage, "next", None)
                .is_err()
        );
    }
    record.boot_id = uuid::Uuid::new_v4();
    record.containment.as_mut().unwrap().owner.boot = record.boot_id;
    restarted.persist(&f.key(), &record).unwrap();
    restarted.reconcile(&f.providers).await.unwrap();
    assert!(restarted.query("fixture", &f.account).unwrap().is_none());
}

#[tokio::test]
async fn account_admission_containment_unavailable_precedes_spawn() {
    struct Refused;
    impl crate::plugin_process::ContainedPluginSpawn for Refused {
        fn spawn_contained(
            &self,
            _: &mut tokio::process::Command,
        ) -> Result<tokio::process::Child> {
            anyhow::bail!(CONTAINMENT_UNAVAILABLE)
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let marker = temp.path().join("ran");
    let started = std::cell::Cell::new(false);
    let failure = crate::plugin_process::run_plugin_command_with_containment_on_started(
        "touch",
        &[marker.display().to_string()],
        b"",
        &Default::default(),
        Some(&Refused),
        || started.set(true),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.error.to_string(), CONTAINMENT_UNAVAILABLE);
    assert!(!failure.started && !started.get() && !marker.exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires delegated writable cgroup v2"]
async fn account_admission_usage_and_reset_wait_for_background_tree() {
    let f = Fixture::new();
    let lease = f.reserve(HolderKind::Usage, "reset");
    let ready = f._dir.path().join("ready");
    let block = f._dir.path().join("block");
    for path in [&ready, &block] {
        rustix::fs::mknodat(
            rustix::fs::CWD,
            path,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::RWXU,
            0,
        )
        .unwrap();
    }
    // The background process closes its inherited stdout and signals readiness
    // through a FIFO, then blocks on another FIFO. No elapsed-time assumption.
    let args = vec!["-c".into(), r#"(echo ready > "$1"; exec cat "$2") >/dev/null 2>&1 & read x < "$1"; cat /proc/self/cgroup"#.into(), "fixture".into(), ready.display().to_string(), block.display().to_string()];
    let env = std::collections::BTreeMap::from([("PATH".into(), std::env::var("PATH").unwrap())]);
    let output = scope(
        Some(lease.clone()),
        run_plugin("sh", &args, b"", &env, || {}),
    )
    .await
    .unwrap();
    let first = f.record().containment.unwrap();
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains(first.directory.file_name().unwrap().to_str().unwrap())
    );
    assert!(
        std::fs::read_to_string(first.directory.join("cgroup.events"))
            .unwrap()
            .contains("populated 1")
    );
    assert!(
        f.admissions()
            .reserve("fixture", &f.account, HolderKind::Login, "busy", None)
            .is_err()
    );
    lease.advance(&f.providers).await.unwrap();
    assert!(!first.directory.exists());
    assert_eq!(f.holder().busy.operation_id, "reset");
    let output = scope(
        Some(lease.clone()),
        run_plugin("sh", &args, b"", &env, || {}),
    )
    .await
    .unwrap();
    assert!(output.status.success());
    let second = f.record().containment.unwrap();
    assert_ne!(first, second);
    assert!(second.directory.join("cgroup.events").exists());
    lease.finish(&f.providers).await.unwrap();
    assert!(!second.directory.exists());
    assert!(
        f.admissions()
            .query("fixture", &f.account)
            .unwrap()
            .is_none()
    );
    drop(lease);
    // A single usage refresh has the same proof boundary through the
    // finite-operation wrapper used by the command handlers.
    let usage = f.reserve(HolderKind::Usage, "usage");
    let identity = finite(Some(usage), &f.providers, async {
        let output = run_plugin("sh", &args, b"", &env, || {}).await.unwrap();
        assert!(output.status.success());
        let identity = f.record().containment.unwrap();
        assert!(
            std::fs::read_to_string(identity.directory.join("cgroup.events"))
                .unwrap()
                .contains("populated 1")
        );
        assert_eq!(f.holder().busy.operation_id, "usage");
        identity
    })
    .await;
    assert!(!identity.directory.exists());
    assert!(
        f.admissions()
            .query("fixture", &f.account)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn machine_floor_helper_ownership_survives_client_exit_until_confirmed() {
    struct Evidence(bool);
    impl ExitEvidence for Evidence {
        async fn confirm_unit(&self, unit: &str, cgroup: Option<&str>, stop: bool) -> Result<()> {
            assert_eq!(unit, "cowboy-auth-floor-fixture.service");
            assert_eq!(cgroup, Some("/app.slice/cowboy-auth-floor-fixture.service"));
            assert!(stop);
            ensure!(self.0, "still populated");
            Ok(())
        }
        async fn reconcile_usage(&self, _: &ProviderAccountId) -> Result<()> {
            unreachable!()
        }
        async fn expected_unit_cgroup(&self, _: &str) -> Result<Option<String>> {
            unreachable!()
        }
        async fn settle_worker_exit(&self, _: WorkerEvidence<'_>) -> Result<()> {
            unreachable!()
        }
    }
    let f = Fixture::new();
    let lease = f.reserve(HolderKind::Usage, "owned-helper");
    lease
        .bind_helper(
            "cowboy-auth-floor-fixture.service",
            "/app.slice/cowboy-auth-floor-fixture.service",
        )
        .unwrap();
    assert_eq!(f.record().helper_units.len(), 1);
    assert!(lease.finish(&Evidence(false)).await.is_err());
    assert!(
        f.admissions()
            .query("fixture", &f.account)
            .unwrap()
            .is_some()
    );
    lease.finish(&Evidence(true)).await.unwrap();
    assert!(
        f.admissions()
            .query("fixture", &f.account)
            .unwrap()
            .is_none()
    );
}
