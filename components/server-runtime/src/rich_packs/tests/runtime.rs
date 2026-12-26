use super::*;
use crate::actor_ledger::Source;
use crate::actor_runtime::{
    ActorRuntimeHost, ActorSnapshot, ProposalExecutor, Turn, TurnAdmission,
};
use crate::home_admission::AdmissionOrigin;
use matrix_codeact_runtime::bluegreen_pool::{
    MultithreadProbe, PoolBackend, PoolGenerationSpec, PoolInstance, WorkerdCommandSpec,
};

mod fixtures {
    include!("../../home_admission/tests/fixtures.rs");

    pub(super) fn owner_key() -> Vec<u8> {
        let _ = pins();
        decode(OWNER)
    }
}

// Only process launch is simulated. Admission, K1, K2, K3 and CAS run on
// the runtime's single writer with a real, pinned generation.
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
    async fn preflight_health(&self, _: &PoolInstance) -> Result<(), String> {
        Ok(())
    }
    async fn terminate_instance(&self, _: &PoolInstance) {}
}

fn turn<'a>(op_id: &'a str, input: Value) -> Turn<'a> {
    Turn {
        actor: "leader",
        component: None,
        delivery: None,
        source: Source::Host,
        owner_scope: AUTH.owner_scope,
        origin: AdmissionOrigin::LocalLoopback,
        home_epoch: 1,
        op_id,
        created_at_ms: now(),
        priority: TransitionPriority::Foreground,
        input,
    }
}

#[tokio::test]
async fn runtime_adopts_committed_grant_and_accepts_sdk_swarm_proposals() -> Result<()> {
    let (dir, writer) = home()?;
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![fixtures::owner_key()],
        Default::default(),
        |_| Ok(()),
    )?;
    let host = ActorRuntimeHost::new(writer, admission, Backend, 128, ProposalExecutor);
    host.apply_authenticated(fixtures::map(1))?;
    let publish = |bytes| -> Result<String> { Ok(host.cas().stage(bytes)?.digest().to_owned()) };
    host.swap_generation(PoolGenerationSpec {
        generation_id: crate::digest::hex_sha256(b"test"),
        bundle_cas_digest: publish(b"bundle")?,
        skills_manifest_cas_digest: publish(b"skills")?,
        mcp_bindings_cas_digest: publish(b"bindings")?,
        memory_mb: 64,
        drain_timeout: Duration::from_secs(2),
        preflight_timeout: Duration::from_secs(1),
        extra_args: vec![],
    })
    .await?;

    let mut snapshot = ActorSnapshot {
        actor_id: "leader".into(),
        version: 0,
        state: Value::Null,
    };
    let swarm = PackOutput::fan_out(
        host.cas(),
        &[Spawn {
            member: "member",
            effect_id: "spawn",
            class: EffectClass::Authoritative,
            reserved_minor: 6,
            payload: b"instruction",
        }],
    )?;
    let mut proposal = swarm.proposal(&snapshot, "begin")?;
    proposal["resources"] = json!([{"type":"bind","binding":{
        "resourceId":"stream","bindingKey":"turn","kind":"stream","metadata":{},"expiresAtMs":now()+60_000
    }}]);
    let begin = turn("begin", proposal);
    snapshot.version = host.turn(&begin).await?.revision;
    assert!(host.turn(&begin).await?.replay);
    let effect = host.effect(AUTH, "spawn")?;
    assert_eq!(effect.class, EffectClass::Authoritative);
    assert_eq!(
        serde_json::from_slice::<Value>(&effect.payload)?["sha256"],
        swarm.objects()[0].digest()
    );

    let grant = host.resource("leader", "turn", "stream")?;
    let mut foreign = grant.clone();
    foreign.owner_actor = "other".into();
    assert!(StreamBroker::adopt(&host, foreign, 64).is_err());
    let mut stream = StreamBroker::adopt(&host, grant.clone(), 64)?;
    stream.append(&grant, b"result")?;
    let renewed = stream.renew(&grant, grant.expires_at_ms + 60_000)?;
    assert!(stream.read(&grant).is_err());
    let pin = stream.finalize_to_cas(host.cas(), &renewed)?;
    assert!(host.resource("leader", "turn", "stream").is_err());
    assert!(StreamBroker::adopt(&host, renewed, 64).is_err());

    let results = PackOutput::aggregate(
        host.cas(),
        "leader",
        &[MemberResult {
            member: "member",
            payload: &host.cas().read(pin.digest())?,
        }],
    )?;
    let finish = turn("finish", results.proposal(&snapshot, "finish")?);
    assert_eq!(host.turn(&finish).await?.revision, 2);
    assert_eq!(host.diagnostics()?.unsettled_effects, 1);
    host.shutdown().await?;
    drop(host);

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
    assert_eq!(scalar(&writer, "SELECT count(*) FROM messages")?, 2);
    assert_eq!(scalar(&writer, "SELECT sum(reserved) FROM budget")?, 6);
    assert_eq!(scalar(&writer, "SELECT count(*) FROM log_objects")?, 2);
    assert_eq!(writer.cas().read(pin.digest())?, b"result");
    Ok(())
}
