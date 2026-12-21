use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    actor_runtime::{
        ActorPackExecutor, ActorRuntimeHost, ActorSnapshot, TurnAdmission,
        WorkerdActorPackExecutor, tests as actors,
    },
};
use matrix_codeact_runtime::bluegreen_pool::{SystemMultithreadProbe, SystemWorkerdSpawner};
use serde_json::{Value, json};
use tokio::{runtime::Handle, sync::Barrier};

async fn spawner() -> Result<Arc<SystemWorkerdSpawner>> {
    let path = std::env::var_os("PATH").unwrap();
    let bin = std::env::split_paths(&path)
        .map(|p| p.join("workerd"))
        .find(|p| p.is_file())
        .expect("run inside nix develop with pinned workerd");
    Ok(Arc::new(SystemWorkerdSpawner::new(
        SystemMultithreadProbe::new(bin).await?,
        Default::default(),
    )))
}

fn artifact(version: &str, capability: &str) -> Vec<u8> {
    let source = r#"export default {async fetch(request) {
    const path=new URL(request.url).pathname;
    if (path==='/healthz') return new Response('ok');
    if (request.method!=='POST'||path!=='/transition') return new Response(null,{status:400});
    const {snapshot,op_id,input}=await request.json();
    return new Response(JSON.stringify({
        actorId:snapshot.actorId,expectedVersion:snapshot.version,opId:op_id,
        state:{release:'VERSION',value:input.state.value,prior:snapshot.state?.release},
        events:[],messages:[],wakes:[],effects:[],reservations:[],resources:[],objects:[]
    }));
}}"#
    .replace("VERSION", version);
    serde_json::to_vec(&json!({
    "schema":"dravengarden.matrix.actor-pack/v1","host_id":"hawk","component_id":"test",
    "generation_id":digest(version.as_bytes()),"origin":"FirstParty","capabilities":[capability],
    "memory_mb":64,"reader_version":1,"writer_version":1,"module_source":source,
    "skills_manifest":"[]","mcp_bindings":"{}"
    }))
    .unwrap()
}

async fn deploy(
    a: &DeployActivator,
    pool: &Arc<DeployPool<Arc<SystemWorkerdSpawner>>>,
    bytes: &[u8],
    previous: Option<&[u8]>,
) -> Result<Outcome> {
    let pack: ActorPackArtifact = serde_json::from_slice(bytes)?;
    let mut req = request(bytes, previous, None);
    req.pack_manifest = PackManifest::Pack {
        kind: PackKind::TypeScriptActor,
        origin: pack.origin,
        capabilities: pack.capabilities.into_iter().collect(),
    };
    a.activate_pack(req, bytes.to_vec(), pool.clone()).await
}

// Hold real evaluations at the lease boundary until green takes traffic.
struct Paused {
    real: WorkerdActorPackExecutor,
    entered: Arc<Barrier>,
    resume: Arc<Barrier>,
}
impl ActorPackExecutor for Paused {
    async fn execute(
        &self,
        instance: &PoolInstance,
        snapshot: &ActorSnapshot,
        op: &str,
        input: &Value,
    ) -> Result<Value> {
        if op.starts_with("hold") {
            self.entered.wait().await;
            self.resume.wait().await;
        }
        self.real.execute(instance, snapshot, op, input).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_blue_green_k1_and_rollback() -> Result<()> {
    timeout(Duration::from_secs(60), exercise()).await?
}

async fn exercise() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let writer = HomeWriter::open(
        dir.path(),
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?;
    let db = writer.checkpoints().clone();
    let state = |actor: &str| -> Result<Value> {
        db.with_reader(|conn| {
            let bytes: Vec<u8> =
                conn.query_row("SELECT state FROM actors WHERE actor=?1", [actor], |r| {
                    r.get(0)
                })?;
            Ok(serde_json::from_slice::<Value>(&bytes)?["state"].clone())
        })
    };
    let backend = spawner().await?;
    let pool = DeployPool::new(backend.clone(), 128);
    let path = dir.path().join("deploy");
    let local = LocalPackDeployHost::new(
        Arc::new(writer.cas().clone()),
        backend.clone(),
        Handle::current(),
    );
    let a = DeployActivator::open(
        &path,
        profile(),
        local,
        Client {
            path: path.clone(),
            online: Some(false),
        },
    )?;
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![actors::fixtures::owner_key()],
        Default::default(),
        |_| Ok(()),
    )?;
    let entered = Arc::new(Barrier::new(3));
    let resume = Arc::new(Barrier::new(3));
    let runtime = ActorRuntimeHost::with_deploy_pool(
        writer,
        admission,
        &pool,
        Paused {
            real: WorkerdActorPackExecutor::new(backend.clone()),
            entered: entered.clone(),
            resume: resume.clone(),
        },
    );
    let v1 = artifact("v1", "read");
    let v2 = artifact("v2", "read");
    assert_eq!(
        deploy(&a, &pool, &artifact("privileged", "secret"), None)
            .await
            .unwrap_err()
            .downcast::<Error>()?,
        Error::MissingApproval
    );
    assert_eq!(deploy(&a, &pool, &v1, None).await?, Outcome::Normal);
    let first = actors::request(1, "actor", "first", 0);
    let receipt = runtime.turn(&first).await?;
    assert_eq!(receipt.revision, 1);
    assert!(!receipt.replay);
    let replay = runtime.turn(&first).await?;
    assert!(replay.replay);
    assert_eq!(receipt.id, replay.id);
    assert_eq!(state("actor")?, json!({"release":"v1","value":1}));
    let left = actors::request(1, "left", "hold-left", 0);
    let right = actors::request(1, "right", "hold-right", 0);
    let swap = async {
        entered.wait().await;
        assert_eq!(pool.diagnostics().active_leases, 2);
        deploy(&a, &pool, &v2, Some(&v1)).await
    };
    let green = async {
        while !pool.diagnostics().draining {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        runtime
            .turn(&actors::request(1, "actor", "second", 1))
            .await?;
        assert_eq!(
            state("actor")?,
            json!({"release":"v2","prior":"v1","value":1})
        );
        resume.wait().await;
        Ok::<_, anyhow::Error>(())
    };
    let (one, two, outcome, _) =
        tokio::try_join!(runtime.turn(&left), runtime.turn(&right), swap, green)?;
    assert_eq!(
        (one.revision, two.revision, outcome),
        (1, 1, Outcome::Normal)
    );
    for actor in ["left", "right"] {
        assert_eq!(state(actor)?["release"], "v1");
    }
    assert!(
        matches!(pool.diagnostics().last_outcome,Some(PromotionOutcome::Swap(Ok(s))) if s.drain==Some(DrainOutcome::Clean))
    );
    assert_eq!(
        deploy(&a, &pool, &v1, Some(&v2)).await?,
        Outcome::RollbackToLastAccepted
    );
    runtime
        .turn(&actors::request(1, "actor", "third", 2))
        .await?;
    assert_eq!(
        state("actor")?,
        json!({"release":"v1","prior":"v2","value":1})
    );
    let instance = pool.acquire()?;
    let instance_copy = PoolInstance {
        launch_id: instance.instance().launch_id,
        color: instance.instance().color,
        generation: instance.instance().generation.clone(),
    };
    drop(instance);
    assert_eq!(runtime.shutdown().await?, Some(DrainOutcome::Clean));
    assert!(backend.connect_instance(&instance_copy).await.is_err());
    Ok(())
}

#[tokio::test]
async fn strict_pack_inspection_and_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let writer = HomeWriter::open(
        dir.path(),
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
    )?;
    let backend = spawner().await?;
    let cas = Arc::new(writer.cas().clone());
    let local = || LocalPackDeployHost::new(cas.clone(), backend.clone(), Handle::current());
    let v1 = artifact("v1", "read");
    let host = local();
    assert!(host.inspect("other", "test", &v1).is_err());
    assert!(host.inspect("hawk", "other", &v1).is_err());
    for (key, value) in [
        ("unexpected", json!(true)),
        ("schema", json!("other")),
        ("memory_mb", json!(3585)),
        ("generation_id", json!("v1")),
        ("module_source", json!(" ")),
        ("capabilities", json!(["bad name"])),
    ] {
        let mut invalid: Value = serde_json::from_slice(&v1)?;
        invalid[key] = value;
        assert!(
            host.inspect("hawk", "test", &serde_json::to_vec(&invalid)?)
                .is_err()
        );
    }
    let path = dir.path().join("deploy");
    let open = || {
        DeployActivator::open(
            &path,
            profile(),
            local(),
            Client {
                path: path.clone(),
                online: Some(false),
            },
        )
    };
    let pool = DeployPool::new(backend.clone(), 128);
    let a = open()?;
    deploy(&a, &pool, &v1, None).await?;
    let spec = host.inspect("hawk", "test", &v1)?.generation.unwrap();
    let pack: ActorPackArtifact = serde_json::from_slice(&v1)?;
    assert_eq!(
        cas.read(&spec.bundle_cas_digest)?,
        pack.module_source.as_bytes()
    );
    assert_eq!(
        cas.read(&spec.skills_manifest_cas_digest)?,
        pack.skills_manifest.as_bytes()
    );
    assert_eq!(
        cas.read(&spec.mcp_bindings_cas_digest)?,
        pack.mcp_bindings.as_bytes()
    );
    pool.shutdown().await?;
    drop(a);
    let reopened = open()?;
    let next = reopened
        .0
        .lock()
        .unwrap()
        .host
        .inspect("hawk", "test", &v1)?;
    assert_eq!((next.dataset_floor, next.installed_writer), (1, Some(1)));
    Ok(())
}
