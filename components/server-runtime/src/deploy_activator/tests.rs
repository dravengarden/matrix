use super::*;
use DeployApprovalError as Error;
use DeployAuthorizationOutcome as Outcome;
use fixtures::{NOW, profile, sign};
use matrix_codeact_runtime::bluegreen_pool::{MultithreadProbe, PoolInstance, WorkerdCommandSpec};
use matrix_server_auth::netmap::PackOrigin;
use std::{fs, path::PathBuf, time::Duration};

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
                drain_timeout: Duration::from_secs(1),
                preflight_timeout: Duration::from_secs(1),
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
        Ok(ConsumptionConfirmation {
            request_id: c.request_id.clone(),
            intent_id: c.intent_id.clone(),
            revision: c.expected_revision + 2,
            consume_until: c.expires_at,
            confirmed_at_ms: NOW,
        })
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
        a.activate_pack(req, bytes.to_vec(), PoolSupervisor::new(Backend, 256))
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
            a.activate_pack(req, bytes.to_vec(), PoolSupervisor::new(Backend, 256))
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
    let pool = PoolSupervisor::new(Backend, 256);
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
            PoolSupervisor::new(Backend, 256)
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
        a.activate_pack(
            forged,
            b"secret".to_vec(),
            PoolSupervisor::new(Backend, 256)
        )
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
        Error::ReceiptReplayed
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
