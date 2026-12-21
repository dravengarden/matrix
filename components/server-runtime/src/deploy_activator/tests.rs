use super::*;
use DeployApprovalError as Error;
use DeployAuthorizationOutcome as Outcome;
use fixtures::{NOW, profile, sign};
use matrix_codeact_runtime::bluegreen_pool::{
    DrainOutcome, MultithreadProbe, PoolInstance, PromotionOutcome, WorkerdCommandSpec,
};
use matrix_server_auth::netmap::PackOrigin;
use std::{fs, path::PathBuf, time::Duration};
use tokio::{sync::Notify, time::timeout};

struct Backend;
impl MultithreadProbe for Backend {
    fn supports_multithreaded(&self) -> bool {
        true
    }
}
impl PoolBackend for Backend {
    async fn spawn_candidate(
        &self,
        _: &PoolInstance,
        _: &WorkerdCommandSpec,
    ) -> Result<(), String> {
        Ok(())
    }
    async fn preflight_health(&self, instance: &PoolInstance) -> Result<(), String> {
        if instance.generation.bundle_cas_digest == digest(b"broken") {
            return Err("broken bundle".into());
        }
        Ok(())
    }
    async fn terminate_instance(&self, _: &PoolInstance) {}
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn manifest(bytes: &[u8]) -> PackManifest {
    match bytes {
        b"core" | b"reader" | b"obsolete" => PackManifest::CoreBinary,
        b"config" => PackManifest::HostConfig,
        _ => PackManifest::Pack {
            kind: PackKind::TypeScriptActor,
            origin: PackOrigin::FirstParty,
            capabilities: [if bytes == b"broken" {
                "secret"
            } else {
                std::str::from_utf8(bytes).unwrap()
            }
            .to_owned()]
            .into(),
        },
    }
}

struct Host {
    writer: Option<u64>,
}
impl DeployHost for Host {
    fn inspect(&self, host: &str, component: &str, bytes: &[u8]) -> Result<Candidate> {
        ensure!(host == "hawk" && component == "test");
        let manifest = manifest(bytes);
        let generation =
            matches!(manifest, PackManifest::Pack { .. }).then(|| PoolGenerationSpec {
                generation_id: digest(bytes),
                bundle_cas_digest: digest(bytes),
                skills_manifest_cas_digest: digest(b"skills"),
                mcp_bindings_cas_digest: digest(b"bindings"),
                memory_mb: 128,
                drain_timeout: Duration::from_secs(15),
                preflight_timeout: Duration::from_secs(15),
                extra_args: vec![],
            });
        Ok(Candidate {
            manifest,
            generation,
            dataset_floor: 2,
            reader_version: if bytes == b"obsolete" { 1 } else { 2 },
            installed_writer: self.writer,
            writer_version: (bytes != b"reader").then_some(2),
        })
    }
    fn advance_floor(&mut self, _: &AcceptedReleaseRecord) -> Result<()> {
        Ok(())
    }
    fn trial(&mut self, _: &str, bytes: &[u8], mode: TrialMode) -> Result<()> {
        if bytes == b"reader" && self.writer.is_some() {
            assert_eq!(mode, TrialMode::Recovery);
        }
        Ok(())
    }
}

struct Client {
    path: PathBuf,
    online: Option<bool>,
}
impl DeployConsumeClient for Client {
    fn consume(
        &mut self,
        c: &Consumption,
    ) -> cardea_authorization::Result<ConsumptionConfirmation> {
        let online = self.online.expect("unexpected online consume");
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(&self.path).unwrap()).unwrap();
        assert_eq!(
            state["consumed"].as_array().unwrap().last().unwrap()["receipt_id"],
            c.receipt_id
        );
        if !online {
            return Err(cardea_authorization::Error::Unavailable);
        }
        assert_eq!(
            state["consumed"].as_array().unwrap().last().unwrap()["phase"],
            "Prepared"
        );
        Ok(confirmation(c))
    }
    fn reconcile(&self, c: &Consumption) -> cardea_authorization::Result<ConsumptionConfirmation> {
        if self.online != Some(true) {
            return Err(cardea_authorization::Error::Unavailable);
        }
        Ok(confirmation(c))
    }
}
fn confirmation(c: &Consumption) -> ConsumptionConfirmation {
    ConsumptionConfirmation {
        approved_digest: c.approved_digest.clone(),
        receipt_jti: c.receipt_id.clone(),
        request_id: c.request_id.clone(),
        intent_id: c.intent_id.clone(),
        revision: c.expected_revision + 2,
        consume_until: c.expires_at,
        confirmed_at_ms: NOW,
    }
}

fn open(path: &Path, online: Option<bool>, writer: Option<u64>) -> Result<DeployActivator> {
    let a = DeployActivator::open(
        path,
        profile(),
        Host { writer },
        Client {
            path: path.into(),
            online,
        },
    )?;
    a.0.lock().unwrap().now = || NOW;
    Ok(a)
}
fn request(bytes: &[u8], previous: Option<&[u8]>, id: Option<u8>) -> DeployAuthorizationRequest {
    let mut req = DeployAuthorizationRequest {
        target_host_id: "hawk".into(),
        component_id: "test".into(),
        pack_manifest: manifest(bytes),
        artifact_digest: digest(bytes),
        expected_current_digest: previous.map(digest),
        release_id: "release".into(),
        approval_proof: None,
    };
    if let Some(id) = id {
        sign(&mut req, id, |_, _| {});
    }
    req
}

async fn run(a: &DeployActivator, bytes: &[u8], id: Option<u8>) -> Result<Outcome> {
    let req = request(bytes, None, id);
    if matches!(req.pack_manifest, PackManifest::Pack { .. }) {
        a.activate_pack(req, bytes.to_vec(), DeployPool::new(Backend, 256))
            .await
    } else {
        a.activate_component(req, bytes.to_vec()).await
    }
}

#[tokio::test]
async fn privileged_deployments_require_hybrid_receipts_and_fence_replay() {
    for bytes in [
        b"secret".as_slice(),
        b"custody",
        b"deploy",
        b"netmap",
        b"host-admin",
        b"core",
        b"config",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        let a = open(&path, Some(true), None).unwrap();
        assert_eq!(
            run(&a, bytes, None)
                .await
                .unwrap_err()
                .downcast::<Error>()
                .unwrap(),
            Error::MissingApproval
        );
        assert_eq!(
            run(&a, bytes, Some(3)).await.unwrap(),
            Outcome::CardeaApproved
        );
        drop(a);
        let a = open(&path, None, None).unwrap();
        assert_eq!(
            run(&a, bytes, Some(3))
                .await
                .unwrap_err()
                .downcast::<Error>()
                .unwrap(),
            Error::ReceiptReplayed
        );
        let req = request(bytes, Some(bytes), None);
        let rollback = if matches!(req.pack_manifest, PackManifest::Pack { .. }) {
            a.activate_pack(req, bytes.to_vec(), DeployPool::new(Backend, 256))
                .await
        } else {
            a.activate_component(req, bytes.to_vec()).await
        };
        assert_eq!(rollback.unwrap(), Outcome::RollbackToLastAccepted);
    }
}

#[tokio::test]
async fn normal_hot_swap_and_failed_privileged_trial_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let pool = DeployPool::new(Backend, 256);
    let a = open(&path, None, None).unwrap();
    assert_eq!(
        a.activate_pack(request(b"read", None, None), b"read".to_vec(), pool.clone())
            .await
            .unwrap(),
        Outcome::Normal
    );
    let active = pool.acquire().unwrap().instance().launch_id;
    drop(a);
    let a = open(&path, Some(true), None).unwrap();
    let failed = || request(b"broken", Some(b"read"), Some(9));
    let err = a
        .activate_pack(failed(), b"broken".to_vec(), pool.clone())
        .await
        .unwrap_err();
    assert!(matches!(
        err.downcast::<matrix_codeact_runtime::bluegreen_pool::PoolError>()
            .unwrap(),
        matrix_codeact_runtime::bluegreen_pool::PoolError::PreflightFailed(_)
    ));
    assert_eq!(pool.acquire().unwrap().instance().launch_id, active);
    drop(a);
    let a = open(&path, None, None).unwrap();
    assert_eq!(
        a.activate_pack(failed(), b"broken".to_vec(), pool.clone())
            .await
            .unwrap_err()
            .downcast::<Error>()
            .unwrap(),
        Error::ReceiptReplayed
    );
    pool.shutdown().await.unwrap();
    assert_eq!(
        a.activate_pack(
            request(b"read", Some(b"read"), None),
            b"read".to_vec(),
            DeployPool::new(Backend, 256)
        )
        .await
        .unwrap(),
        Outcome::RollbackToLastAccepted
    );
}

#[tokio::test]
async fn uncertain_consume_and_untrusted_candidate_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let a = open(&path, Some(false), None).unwrap();
    assert!(open(&path, None, None).is_err());
    assert!(
        a.activate_component(request(b"core", None, Some(1)), b"config".to_vec())
            .await
            .is_err()
    );
    let mut forged = request(b"secret", None, None);
    forged.pack_manifest = manifest(b"read");
    assert!(
        a.activate_pack(forged, b"secret".to_vec(), DeployPool::new(Backend, 256))
            .await
            .is_err()
    );
    assert_eq!(
        run(&a, b"core", Some(1))
            .await
            .unwrap_err()
            .downcast::<Error>()
            .unwrap(),
        Error::PersistenceFailed
    );
    drop(a);
    let a = open(&path, None, None).unwrap();
    assert_eq!(
        run(&a, b"core", Some(1))
            .await
            .unwrap_err()
            .downcast::<Error>()
            .unwrap(),
        Error::PersistenceFailed
    );
    drop(a);
    fs::write(&path, b"{").unwrap();
    assert!(open(&path, None, None).is_err());
}

#[tokio::test]
async fn only_compatible_recovery_may_omit_installed_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let a = open(&path, Some(true), Some(2)).unwrap();
    assert!(run(&a, b"reader", Some(1)).await.is_err());
    assert!(run(&a, b"obsolete", Some(2)).await.is_err());
    drop(a);
    let a = open(&path, Some(true), None).unwrap();
    run(&a, b"reader", Some(3)).await.unwrap();
    drop(a);
    let a = open(&path, None, Some(2)).unwrap();
    assert_eq!(
        a.activate_component(
            request(b"reader", Some(b"reader"), None),
            b"reader".to_vec()
        )
        .await
        .unwrap(),
        Outcome::RollbackToLastAccepted
    );
}

fn snapshot(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

struct ReconcileOnly;
impl DeployConsumeClient for ReconcileOnly {
    fn consume(
        &mut self,
        _: &Consumption,
    ) -> cardea_authorization::Result<ConsumptionConfirmation> {
        panic!("cannot repeat consume")
    }
    fn reconcile(&self, c: &Consumption) -> cardea_authorization::Result<ConsumptionConfirmation> {
        Ok(confirmation(c))
    }
}

#[tokio::test]
async fn lost_response_reconciles_only_the_exact_prepared_or_confirmed_request() {
    for confirmed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        let a = open(&path, Some(false), None).unwrap();
        assert!(run(&a, b"core", Some(1)).await.is_err());
        drop(a);
        let mut state = snapshot(&path);
        let fence = &mut state["consumed"][0];
        assert_eq!(fence["phase"], "Prepared");
        assert_eq!(fence["expected_revision"], 5);
        assert_eq!(fence["approved_digest"].as_str().unwrap().len(), 43);
        if confirmed {
            // Simulate a crash after durable confirmation and before start.
            fence["phase"] = serde_json::json!({"Confirmed":{"consume_until":NOW/1000+120}});
            fs::write(&path, state.to_string()).unwrap();
        }
        let a =
            DeployActivator::open(&path, profile(), Host { writer: None }, ReconcileOnly).unwrap();
        a.0.lock().unwrap().now = || NOW;
        let mut different = request(b"core", None, Some(1));
        different.approval_proof.as_mut().unwrap().revision += 1;
        assert_eq!(
            a.activate_component(different, b"core".to_vec())
                .await
                .unwrap_err()
                .downcast::<Error>()
                .unwrap(),
            Error::ReceiptReplayed
        );
        assert_eq!(
            run(&a, b"config", Some(1))
                .await
                .unwrap_err()
                .downcast::<Error>()
                .unwrap(),
            Error::ReceiptReplayed
        );
        assert_eq!(
            run(&a, b"core", Some(1)).await.unwrap(),
            Outcome::CardeaApproved
        );
        assert_eq!(snapshot(&path)["consumed"][0]["phase"], "Started");
        drop(a);
        let a = open(&path, None, None).unwrap();
        assert_eq!(
            run(&a, b"core", Some(1))
                .await
                .unwrap_err()
                .downcast::<Error>()
                .unwrap(),
            Error::ReceiptReplayed
        );
    }
}

#[tokio::test]
async fn preflight_does_not_reserve_or_consume_doomed_approvals() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let a = open(&path, None, Some(2)).unwrap();
    assert_eq!(
        run(&a, b"reader", Some(2))
            .await
            .unwrap_err()
            .downcast::<Error>()
            .unwrap(),
        Error::InvalidRequest
    );
    let pool = DeployPool::new(Backend, 64);
    assert_eq!(
        a.activate_pack(
            request(b"secret", None, Some(3)),
            b"secret".to_vec(),
            pool.clone()
        )
        .await
        .unwrap_err()
        .downcast::<Error>()
        .unwrap(),
        Error::InvalidRequest
    );
    assert!(pool.acquire().is_err());
    assert_eq!(snapshot(&path)["consumed"], serde_json::json!([]));
    drop(a);
    let a = open(&path, Some(true), None).unwrap();
    assert_eq!(
        run(&a, b"secret", Some(3)).await.unwrap(),
        Outcome::CardeaApproved
    );
}

struct FloorHost {
    path: PathBuf,
    floors: Arc<Mutex<Vec<String>>>,
    fail_commit: bool,
    fail_floor: bool,
}
impl DeployHost for FloorHost {
    fn inspect(&self, host: &str, component: &str, bytes: &[u8]) -> Result<Candidate> {
        Host { writer: None }.inspect(host, component, bytes)
    }
    fn trial(&mut self, _: &str, bytes: &[u8], mode: TrialMode) -> Result<()> {
        assert_eq!(mode, TrialMode::Forward);
        if bytes != b"read" {
            assert_eq!(snapshot(&self.path)["consumed"][0]["phase"], "Started");
        }
        if self.fail_commit {
            // Move the locked directory intact so the next atomic write fails.
            let parent = self.path.parent().unwrap();
            fs::rename(parent, parent.with_extension("saved"))?;
        }
        Ok(())
    }
    fn advance_floor(&mut self, record: &AcceptedReleaseRecord) -> Result<()> {
        assert_eq!(
            snapshot(&self.path)["accepted"][0]["artifact_digest"],
            record.artifact_digest
        );
        ensure!(!self.fail_floor, "floor unavailable");
        self.floors
            .lock()
            .unwrap()
            .push(record.artifact_digest.clone());
        Ok(())
    }
}

#[derive(Default)]
struct Stages {
    checking: Notify,
    healthy: Notify,
    terminating: Notify,
    reaped: Notify,
    terminated: Mutex<Vec<String>>,
}

struct ControlledBackend(Arc<Stages>);

impl MultithreadProbe for ControlledBackend {
    fn supports_multithreaded(&self) -> bool {
        true
    }
}

impl PoolBackend for ControlledBackend {
    async fn spawn_candidate(
        &self,
        _: &PoolInstance,
        _: &WorkerdCommandSpec,
    ) -> Result<(), String> {
        Ok(())
    }
    async fn preflight_health(&self, instance: &PoolInstance) -> Result<(), String> {
        if instance.generation.bundle_cas_digest == digest(b"secret") {
            self.0.checking.notify_one();
            self.0.healthy.notified().await;
        }
        Ok(())
    }
    async fn terminate_instance(&self, instance: &PoolInstance) {
        let bundle = &instance.generation.bundle_cas_digest;
        if *bundle == digest(b"secret") {
            self.0.terminating.notify_one();
            timeout(Duration::from_secs(10), self.0.reaped.notified())
                .await
                .expect("release candidate cleanup");
        }
        self.0.terminated.lock().unwrap().push(bundle.clone());
    }
}

fn promote_secret(
    a: DeployActivator,
    pool: Arc<DeployPool<ControlledBackend>>,
    previous: Option<&'static [u8]>,
) -> tokio::task::JoinHandle<Result<Outcome>> {
    tokio::spawn(async move {
        a.activate_pack(
            request(b"secret", previous, Some(7)),
            b"secret".to_vec(),
            pool,
        )
        .await
    })
}

#[tokio::test]
async fn new_turns_route_without_a_gap_during_preflight_and_in_flight_drain() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state");
    let stages = Arc::new(Stages::default());
    let pool = DeployPool::new(ControlledBackend(stages.clone()), 256);
    let a = open(&path, Some(true), None).unwrap();
    a.activate_pack(request(b"read", None, None), b"read".to_vec(), pool.clone())
        .await
        .unwrap();
    let old = pool.acquire().unwrap();
    let task = promote_secret(a, pool.clone(), Some(b"read"));
    timeout(Duration::from_secs(5), stages.checking.notified())
        .await
        .unwrap();
    assert_eq!(
        pool.acquire().unwrap().instance().launch_id,
        old.instance().launch_id
    );
    assert_eq!(
        snapshot(&path)["accepted"][0]["artifact_digest"],
        digest(b"read")
    );
    stages.healthy.notify_one();
    let new = timeout(Duration::from_secs(5), async {
        loop {
            let lease = pool.acquire().expect("a new turn must always have a route");
            if lease.instance().launch_id != old.instance().launch_id {
                break lease;
            }
            drop(lease);
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        new.instance().generation.bundle_cas_digest,
        digest(b"secret")
    );
    assert_eq!(
        snapshot(&path)["accepted"][0]["artifact_digest"],
        digest(b"secret")
    );
    assert!(pool.diagnostics().draining);
    assert!(!task.is_finished());
    assert_eq!(
        pool.acquire().unwrap().instance().launch_id,
        new.instance().launch_id
    );
    assert!(stages.terminated.lock().unwrap().is_empty());
    drop(old);
    assert_eq!(task.await.unwrap().unwrap(), Outcome::CardeaApproved);
    assert!(matches!(
        pool.diagnostics().last_outcome,
        Some(PromotionOutcome::Swap(Ok(result))) if result.drain == Some(DrainOutcome::Clean)
    ));
    assert_eq!(*stages.terminated.lock().unwrap(), vec![digest(b"read")]);
    drop(new);
    stages.reaped.notify_one();
    pool.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_commit_reaps_only_the_unrouted_candidate_and_preserves_the_floor() {
    for previous in [None, Some(b"read".as_slice())] {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("data");
        fs::create_dir(&parent).unwrap();
        let path = parent.join("state");
        let stages = Arc::new(Stages::default());
        let pool = DeployPool::new(ControlledBackend(stages.clone()), 256);
        if let Some(bytes) = previous {
            let a = open(&path, None, None).unwrap();
            a.activate_pack(request(bytes, None, None), bytes.to_vec(), pool.clone())
                .await
                .unwrap();
        }
        let floors = Arc::new(Mutex::new(vec![]));
        let host = FloorHost {
            path: path.clone(),
            floors: floors.clone(),
            fail_commit: true,
            fail_floor: false,
        };
        let a = DeployActivator::open(
            &path,
            profile(),
            host,
            Client {
                path: path.clone(),
                online: Some(true),
            },
        )
        .unwrap();
        a.0.lock().unwrap().now = || NOW;
        let before = floors.lock().unwrap().clone();
        let old = previous.map(|_| pool.acquire().unwrap());
        let assert_unchanged = || {
            if let Some(old) = &old {
                assert_eq!(
                    pool.acquire().unwrap().instance().launch_id,
                    old.instance().launch_id
                );
            } else {
                assert!(matches!(pool.acquire(), Err(PoolError::NoActiveGeneration)));
            }
            assert!(!pool.diagnostics().draining);
        };
        let task = promote_secret(a, pool.clone(), previous);
        timeout(Duration::from_secs(5), stages.checking.notified())
            .await
            .unwrap();
        assert_unchanged();
        stages.healthy.notify_one();
        timeout(Duration::from_secs(5), stages.terminating.notified())
            .await
            .unwrap();
        assert_unchanged();
        stages.reaped.notify_one();
        let result = task.await.unwrap();
        assert_unchanged();
        assert_eq!(*stages.terminated.lock().unwrap(), vec![digest(b"secret")]);
        drop(old);
        assert_eq!(
            result.unwrap_err().downcast::<Error>().unwrap(),
            Error::PersistenceFailed
        );
        assert_eq!(*floors.lock().unwrap(), before);
        assert_eq!(pool.diagnostics().bundle_cas_digest, previous.map(digest));
        assert_eq!(pool.acquire().is_ok(), previous.is_some());
        fs::rename(parent.with_extension("saved"), &parent).unwrap();
        let state = snapshot(&path);
        assert_eq!(
            state["accepted"][0]["artifact_digest"].as_str(),
            previous.map(digest).as_deref()
        );
        assert_eq!(state["consumed"][0]["phase"], "Started");
        let a = open(&path, None, None).unwrap();
        assert_eq!(
            a.activate_pack(
                request(b"secret", previous, Some(7)),
                b"secret".to_vec(),
                pool.clone()
            )
            .await
            .unwrap_err()
            .downcast::<Error>()
            .unwrap(),
            Error::ReceiptReplayed
        );
    }
}

#[tokio::test]
async fn floor_updates_follow_durable_pack_and_component_acceptance_and_recover_on_open() {
    for bytes in [b"secret".as_slice(), b"core"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state");
        let floors = Arc::new(Mutex::new(vec![]));
        let host = |fail_floor| FloorHost {
            path: path.clone(),
            floors: floors.clone(),
            fail_commit: false,
            fail_floor,
        };
        let client = || Client {
            path: path.clone(),
            online: Some(true),
        };
        let a = DeployActivator::open(&path, profile(), host(true), client()).unwrap();
        a.0.lock().unwrap().now = || NOW;
        assert!(run(&a, bytes, Some(8)).await.is_err());
        assert_eq!(
            snapshot(&path)["accepted"][0]["artifact_digest"],
            digest(bytes)
        );
        assert!(floors.lock().unwrap().is_empty());
        drop(a);
        assert!(DeployActivator::open(&path, profile(), host(true), client()).is_err());
        let _restored = DeployActivator::open(&path, profile(), host(false), client()).unwrap();
        assert_eq!(*floors.lock().unwrap(), vec![digest(bytes)]);
    }
}

mod wire;

#[cfg(target_os = "linux")]
mod workerd_e2e;

#[tokio::test]
async fn admitted_recovery_replaces_a_different_fallback_only_after_acceptance() -> Result<()> {
    let supervisor = PoolSupervisor::new(Backend, 256);
    let spec = |bytes: &[u8]| -> Result<_> {
        Ok(Host { writer: None }
            .inspect("hawk", "test", bytes)?
            .generation
            .unwrap())
    };
    supervisor.swap_to_candidate(spec(b"stale")?).await?;
    supervisor.swap_to_candidate(spec(b"current")?).await?;
    let admitted = spec(b"read")?;
    let pool = supervisor.clone();
    tokio::task::spawn_blocking(move || {
        assert_eq!(
            pool.rollback_to_lkg_with_accept(admitted.clone(), || Err(PoolError::AcceptanceFailed)),
            Err(PoolError::AcceptanceFailed)
        );
        let before = pool.diagnostics();
        assert_eq!(before.active_generation_id, Some(digest(b"current")));
        assert_eq!(before.lkg_generation_id, Some(digest(b"stale")));
        pool.rollback_to_lkg_with_accept(admitted, || Ok(()))
    })
    .await??;
    let after = supervisor.diagnostics();
    assert_eq!(after.active_generation_id, Some(digest(b"read")));
    assert_eq!(after.lkg_generation_id, None);
    supervisor.shutdown().await?;
    Ok(())
}
