use super::*;
use crate::digest::hex_sha256;
use base64::engine::general_purpose::STANDARD;
use matrix_server_auth::deploy_approval::{
    Consumption, ConsumptionConfirmation, fixtures::profile,
};

pub(super) struct Offline;
impl DeployConsumeClient for Offline {
    fn consume(
        &mut self,
        _: &Consumption,
    ) -> cardea_authorization::Result<ConsumptionConfirmation> {
        panic!("unexpected consume")
    }
    fn reconcile(&self, _: &Consumption) -> cardea_authorization::Result<ConsumptionConfirmation> {
        panic!("unexpected reconcile")
    }
}

const DEPLOY: &str = "/v1/home/packs/deploy";
const TURN: &str = "/v1/home/actors/turn";
const DIAGNOSTICS: &str = "/v1/home/diagnostics";

fn artifact(version: &str) -> Value {
    let source = r#"export default { async fetch(request) {
        const path = new URL(request.url).pathname;
        if (path === '/healthz') return new Response('ok');
        if (request.method !== 'POST' || path !== '/transition') return new Response(null,{status:400});
        const {snapshot, op_id} = await request.json();
        return new Response(JSON.stringify({
            actorId:snapshot.actorId, expectedVersion:snapshot.version, opId:op_id,
            state:{release:'VERSION', prior:snapshot.state?.release},
            events:[], messages:[], wakes:[], effects:[], reservations:[], resources:[], objects:[]
        }));
    }}"#.replace("VERSION",version);
    json!({"schema":"dravengarden.matrix.actor-pack/v1", "host_id":"home","component_id":"test",
        "generation_id":hex_sha256(version.as_bytes()),"origin":"FirstParty","capabilities":["read"],
        "memory_mb":64,"reader_version":1,"writer_version":1,"module_source":source,
        "skills_manifest":"[]","mcp_bindings":"{}"})
}

fn request(pack: &Value, previous: Option<&Value>) -> Value {
    let bytes = pack.to_string();
    json!({"artifact_base64":STANDARD.encode(&bytes), "artifact_digest":hex_sha256(bytes.as_bytes()),
        "release_id":pack["generation_id"],
        "expected_current_digest":previous.map(|p| hex_sha256(p.to_string().as_bytes()))})
}

fn settings(dir: &Path, trusted: &[&Value]) -> Vec<u8> {
    let mut cfg = pack_config(dir);
    cfg["pack_runtime"]["first_party_digests"] = json!(
        trusted
            .iter()
            .map(|pack| hex_sha256(pack.to_string().as_bytes()))
            .collect::<Vec<_>>()
    );
    serde_json::to_vec(&cfg).unwrap()
}

async fn start(bytes: &[u8]) -> Result<OpenedHomeAdmission> {
    open_from_config_json_with_deploy(bytes, Arc::new(|_| Ok(())), |revision| {
        assert_eq!(revision, "policy-1");
        Ok((profile(), Offline))
    })
    .await
}

#[tokio::test]
async fn refuses_netmap_pin_shared_with_deploy_receipts() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut cfg = pack_config(tmp.path());
    cfg["netmap_verifier_keys"] = json!([URL_SAFE_NO_PAD.encode(profile().public_key.as_bytes())]);
    let result = start(&serde_json::to_vec(&cfg)?).await;
    assert!(result.is_err());
    assert!(!tmp.path().join("state").exists());
    Ok(())
}

async fn http(opened: &OpenedHomeAdmission, path: &str, body: Value, status: StatusCode) -> Value {
    let req = if path == DIAGNOSTICS {
        Request::get(path)
    } else {
        Request::post(path)
    };
    let response = app(opened.service.clone())
        .oneshot(
            req.header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let code = response.status();
    let value: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(code, status, "{path} {value}");
    value
}

async fn activate(
    opened: &OpenedHomeAdmission,
    pack: &Value,
    previous: Option<&Value>,
    outcome: &str,
) {
    let body = request(pack, previous);
    let result = http(opened, DEPLOY, body.clone(), StatusCode::OK).await;
    assert_eq!(
        result,
        json!({
            "target_host_id":"home", "component_id":"test", "artifact_digest":body["artifact_digest"],
            "release_id":body["release_id"], "outcome":outcome, "active_generation":pack["generation_id"],
            "lkg_generation":previous.filter(|_| outcome == "normal").map(|p| &p["generation_id"])
        })
    );
    let diag = http(opened, DIAGNOSTICS, Value::Null, StatusCode::OK).await;
    assert_eq!(diag["active_generation"], pack["generation_id"]);
}

async fn commit(opened: &OpenedHomeAdmission, revision: i64, expected: Value) -> Result<()> {
    let receipt = http(
        opened,
        TURN,
        json!({"actor":"actor","op_id":format!("turn-{revision}"),"input":{}}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(receipt["revision"], revision);
    assert_eq!(receipt["replayed"], false);
    assert!(!receipt["receipt_id"].is_null());
    opened.checkpoints.with_reader(|db| {
        let bytes: Vec<u8> =
            db.query_row("SELECT state FROM actors WHERE actor='actor'", [], |r| {
                r.get(0)
            })?;
        assert_eq!(serde_json::from_slice::<Value>(&bytes)?["state"], expected);
        Ok(())
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_pack_hot_swap_and_offline_rollback_preserve_state() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let v1 = artifact("v1");
    let v2 = artifact("v2");
    let opened = start(&settings(tmp.path(), &[&v1, &v2])).await?;
    activate(&opened, &v1, None, "normal").await;
    commit(&opened, 1, json!({"release":"v1"})).await?;
    activate(&opened, &v2, Some(&v1), "normal").await;
    commit(&opened, 2, json!({"release":"v2","prior":"v1"})).await?;
    activate(&opened, &v1, Some(&v2), "rollback_to_last_accepted").await;
    commit(&opened, 3, json!({"release":"v1","prior":"v2"})).await?;
    opened.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_restores_accepted_pack_only_while_trusted() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut v1 = artifact("v1");
    v1["skills_manifest"] = json!(format!("[]{}", " ".repeat(70000)));
    let bytes = settings(tmp.path(), &[&v1]);
    let opened = start(&bytes).await?;
    activate(&opened, &v1, None, "normal").await;
    commit(&opened, 1, json!({"release":"v1"})).await?;
    opened.shutdown().await?;
    drop(opened);
    let opened = start(&bytes).await?;
    let diag = http(&opened, DIAGNOSTICS, Value::Null, StatusCode::OK).await;
    assert_eq!(diag["active_generation"], v1["generation_id"]);
    commit(&opened, 2, json!({"release":"v1","prior":"v1"})).await?;
    opened.shutdown().await?;
    drop(opened);

    let v2 = artifact("v2");
    let opened = start(&settings(tmp.path(), &[&v2])).await?;
    let diag = http(&opened, DIAGNOSTICS, Value::Null, StatusCode::OK).await;
    assert_eq!(diag.get("active_generation"), Some(&Value::Null));
    assert_eq!(
        http(
            &opened,
            DEPLOY,
            request(&v1, Some(&v1)),
            StatusCode::FORBIDDEN
        )
        .await,
        json!({"error":"untrusted_pack_provenance"})
    );
    let replacement = http(&opened, DEPLOY, request(&v2, Some(&v1)), StatusCode::OK).await;
    assert_eq!(replacement["active_generation"], v2["generation_id"]);
    commit(&opened, 3, json!({"release":"v2","prior":"v1"})).await?;
    opened.shutdown().await
}

#[tokio::test]
async fn rejects_untrusted_or_misdirected_pack_deployments() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let v1 = artifact("v1");
    let body = request(&v1, None);
    let disabled = open_from_config_json(
        &serde_json::to_vec(&config(tmp.path()))?,
        Arc::new(|_| Ok(())),
    )
    .await?;
    assert_eq!(
        http(
            &disabled,
            DEPLOY,
            body.clone(),
            StatusCode::SERVICE_UNAVAILABLE
        )
        .await,
        json!({"error":"pack_unavailable"})
    );
    disabled.shutdown().await?;
    drop(disabled);
    let mut privileged = artifact("privileged");
    privileged["capabilities"] = json!(["secret"]);
    let mut undeclared = artifact("undeclared");
    undeclared["mcp_bindings"] = json!(r#"{"bindings":[{"name":"shell.exec"}]}"#);
    let opened = start(&settings(tmp.path(), &[&v1, &privileged, &undeclared])).await?;
    let remote = routes::<()>()
        .layer(Extension(opened.service.clone()))
        .layer(Extension(VerifiedHomeAdmissionOrigin::RemotePeer {
            peer_node_id: "peer".into(),
            presentation_generation: 1,
        }));
    let response = remote
        .oneshot(Request::post(DEPLOY).body(Body::empty())?)
        .await?;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 1024).await?)?,
        json!({"error":"forbidden"})
    );
    for (pack, reason) in [
        (artifact("untrusted"), "untrusted_pack_provenance"),
        (privileged, "approval_required"),
        (undeclared, "undeclared_pack_authority"),
    ] {
        assert_eq!(
            http(&opened, DEPLOY, request(&pack, None), StatusCode::FORBIDDEN).await,
            json!({"error":reason})
        );
    }
    for field in [
        "target_host_id",
        "component_id",
        "artifact_digest",
        "expected_current_digest",
        "pack_manifest",
    ] {
        let mut bad = body.clone();
        bad[field] = if field == "pack_manifest" {
            json!("core_binary")
        } else {
            json!("a".repeat(64))
        };
        assert_eq!(
            http(
                &opened,
                "/api/home-admission/v1/packs/deploy",
                bad,
                StatusCode::CONFLICT
            )
            .await,
            json!({"error":"target_mismatch"})
        );
    }
    let mut bad_proof = body.clone();
    bad_proof["approval_proof"] =
        json!({"intent_id":"id","request_id":"r","revision":1,"receipt":"private details"});
    assert_eq!(
        http(&opened, DEPLOY, bad_proof, StatusCode::FORBIDDEN).await,
        json!({"error":"invalid_receipt"})
    );
    for value in ["", "!", "e30="] {
        let mut bad = body.clone();
        bad["artifact_base64"] = json!(value);
        assert_eq!(
            http(&opened, DEPLOY, bad, StatusCode::BAD_REQUEST).await,
            json!({"error":"invalid_request"})
        );
    }
    opened.shutdown().await
}

#[tokio::test]
async fn pending_deploy_leaves_ingress_available_and_redacts_failures() -> Result<()> {
    use crate::server::home_admission_http::{DeployPayload, backend::PackDeployer};
    use matrix_codeact_runtime::bluegreen_pool::PoolError;
    use tokio::sync::Notify;

    #[derive(Default)]
    struct Paused {
        started: Notify,
        resume: Notify,
    }

    impl PackDeployer for Paused {
        fn component_id(&self) -> &str {
            "test"
        }

        fn deploy(
            &self,
            _: String,
            _: DeployPayload,
        ) -> futures::future::BoxFuture<'_, Result<Value>> {
            Box::pin(async {
                self.started.notify_one();
                self.resume.notified().await;
                Err(PoolError::PreflightFailed("private details".into()).into())
            })
        }
    }

    let tmp = tempfile::tempdir()?;
    let bytes = serde_json::to_vec(&config(tmp.path()))?;
    let opened = open_from_config_json(&bytes, Arc::new(|_| Ok(()))).await?;
    let paused = Arc::new(Paused::default());
    opened.service.home.lock().await.deployers = vec![paused.clone()];
    let deployment = http(
        &opened,
        DEPLOY,
        request(&artifact("v1"), None),
        StatusCode::BAD_GATEWAY,
    );
    let observe = async {
        paused.started.notified().await;
        let diag = http(&opened, DIAGNOSTICS, Value::Null, StatusCode::OK).await;
        assert!(diag["active_generation"].is_null());
        paused.resume.notify_one();
    };
    let (error, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(deployment, observe)
    })
    .await?;
    assert_eq!(error, json!({"error":"pack_activation_failed"}));
    opened.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redeploy_same_accepted_pack_only_after_child_exit() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let v1 = artifact("v1");
    let v2 = artifact("v2");
    let opened = start(&settings(tmp.path(), &[&v1, &v2])).await?;
    activate(&opened, &v1, None, "normal").await;
    activate(&opened, &v2, Some(&v1), "normal").await;
    commit(&opened, 1, json!({"release":"v2"})).await?;
    let redeploy = request(&v2, Some(&v2));
    assert_eq!(
        http(&opened, DEPLOY, redeploy.clone(), StatusCode::BAD_REQUEST).await,
        json!({"error":"invalid_request"})
    );

    // Stop just the process, leaving the supervisor routing to the dead slot.
    let worker = opened.worker.as_ref().unwrap();
    {
        let lease = worker.pool.acquire()?;
        worker.spawner.terminate_instance(lease.instance()).await;
    }
    let failed = http(
        &opened,
        TURN,
        json!({"actor":"actor","op_id":"turn-2","input":{}}),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
    assert_eq!(failed, json!({"error":"home_unavailable"}));
    // A forward redeploy with a fresh approval must fail preflight before consuming it.
    let v2_bytes = v2.to_string();
    let v2_digest = hex_sha256(v2_bytes.as_bytes());
    let mut auth = matrix_server_auth::deploy_approval::DeployAuthorizationRequest {
        target_host_id: "home".into(),
        component_id: "test".into(),
        pack_manifest: crate::deploy_activator::ActorPackArtifact::parse_manifest(
            v2_bytes.as_bytes(),
            "test",
        )?,
        artifact_digest: v2_digest.clone(),
        expected_current_digest: Some(v2_digest),
        release_id: v2["generation_id"].as_str().unwrap().into(),
        approval_proof: None,
    };
    let now = chrono::Utc::now().timestamp();
    matrix_server_auth::deploy_approval::fixtures::sign(&mut auth, 9, |_, claims| {
        claims["uv_at"] = json!(now - 1);
        claims["iat"] = json!(now);
        claims["exp"] = json!(now + 120);
    });
    let proof = auth.approval_proof.unwrap();
    let mut forward = redeploy.clone();
    forward["approval_proof"] = json!({
        "intent_id": proof.intent_id, "request_id": proof.request_id,
        "revision": proof.revision, "receipt": proof.receipt,
    });
    assert_eq!(
        http(&opened, DEPLOY, forward, StatusCode::BAD_REQUEST).await,
        json!({"error":"invalid_request"})
    );
    let result = http(&opened, DEPLOY, redeploy, StatusCode::OK).await;
    assert_eq!(result["outcome"], "rollback_to_last_accepted");
    assert_eq!(result["active_generation"], v2["generation_id"]);
    assert_eq!(result["lkg_generation"], v1["generation_id"]);
    commit(&opened, 2, json!({"release":"v2","prior":"v2"})).await?;
    activate(&opened, &v1, Some(&v2), "rollback_to_last_accepted").await;
    commit(&opened, 3, json!({"release":"v1","prior":"v2"})).await?;
    opened.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_quota_hold_pack_repeats_changes_and_survives_restart() -> Result<()> {
    use crate::account_controls::quota_hold::KnownHolds;
    use crate::server::quota_actor::{COMPONENT, Repeated, repeat};
    let tmp = tempfile::tempdir()?;
    let mut pack: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/actor-sdk-v1/provider-packs/quota-hold.pack.json"
    ))?;
    assert_eq!(pack["component_id"], COMPONENT);
    pack["host_id"] = json!("home");
    let mut cfg: Value = serde_json::from_slice(&settings(tmp.path(), &[&pack]))?;
    cfg["pack_runtime"]["component_id"] = json!(COMPONENT);
    let bytes = serde_json::to_vec(&cfg)?;
    let opened = start(&bytes).await?;
    http(&opened, DEPLOY, request(&pack, None), StatusCode::OK).await;
    // It works under the storm guard, whether or not a session has moved.
    opened.guard().await;

    let now = 1_000_000;
    let limits = json!({"rateLimitsByLimitId": {"c": {"limitName": "Claude and GPT models",
        "primary": {"usedPercent": 100, "resetsAt": 9_000}}}});
    let mut known = KnownHolds::default();
    known.current("a", None);
    let home = &opened.service;
    let agreed = |resynced| Repeated {
        agrees: true,
        resynced,
    };
    let first = known.record("a", Some("gemini"), now, None, 1).unwrap();
    assert_eq!(repeat(home, &first).await?, agreed(true));
    // A change the actor never saw is taken over, not reported as a difference.
    known
        .record("a", None, now, Some(now + 1_000_000), 2)
        .unwrap();
    let third = known
        .record("a", Some("claude_gpt"), now, Some(now + 2_000_000), 3)
        .unwrap();
    assert_eq!(repeat(home, &third).await?, agreed(true));
    known.advance("a", 3, 4);
    let settled = known
        .settle("a", None, Some(&limits), now + 3_600_000)
        .unwrap();
    assert_eq!(repeat(home, &settled).await?, agreed(false));
    // A settlement of the limit alone still moves the actor's revision.
    known.advance("a", 4, 5);
    let moved = known.settle("a", None, None, now + 3_600_000).unwrap();
    assert_eq!(repeat(home, &moved).await?, agreed(false));
    let state = home.local_state("quota:a").await?.unwrap();
    assert_eq!(state["revision"], 5);
    // A result the Pack does not reach is a difference.
    let mut wrong = known
        .record("a", Some("gemini"), now + 3_600_000, None, 6)
        .unwrap();
    let after = std::mem::take(&mut wrong.after);
    assert!(!repeat(home, &wrong).await?.agrees);
    opened.shutdown().await?;
    drop(opened);

    // The actor's holds outlive the Controller.
    let opened = start(&bytes).await?;
    let state = opened.service.local_state("quota:a").await?.unwrap();
    assert_eq!(state["holds"], json!(after.groups));
    assert_eq!(state["revision"], 6);
    let cleared = known.reset("a", now + 3_600_000, 7).unwrap();
    assert_eq!(repeat(&opened.service, &cleared).await?, agreed(false));
    opened.shutdown().await
}

/// A Pack that keeps the inputs its actors took and forwards `to`.
fn relay() -> Value {
    let source = r#"export default { async fetch(request) {
        const path = new URL(request.url).pathname;
        if (path === '/healthz') return new Response('ok');
        const {snapshot, op_id, input, now_ms} = await request.json();
        const reply = {actorId:snapshot.actorId, expectedVersion:snapshot.version, opId:op_id,
            state:[...(snapshot.state ?? []), input.payload ?? 'start'], events:[],
            messages: input.to ? [{recipient:input.to, payload:'hello'}] : [],
            wakes: input.to ? [{atMs: now_ms, payload:'tick'}] : [],
            effects:[], reservations:[], resources:[], objects:[]};
        return new Response(JSON.stringify(reply));
    }}"#;
    let mut pack = artifact("relay");
    pack["component_id"] = json!("relay");
    pack["module_source"] = json!(source);
    pack
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn components_deploy_restore_and_deliver_independently() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (v1, v2, relay) = (artifact("v1"), artifact("v2"), relay());
    let single = settings(tmp.path(), &[&v1, &v2]);
    let mut cfg: Value = serde_json::from_slice(&single)?;
    let digest = hex_sha256(relay.to_string().as_bytes());
    cfg["pack_runtime"]["components"] =
        json!([{"component_id":"relay","max_memory_mb":64,"first_party_digests":[digest]}]);
    let both = serde_json::to_vec(&cfg)?;

    // Adding a component leaves an accepted release of the first alone.
    let opened = start(&single).await?;
    activate(&opened, &v1, None, "normal").await;
    commit(&opened, 1, json!({"release":"v1"})).await?;
    opened.shutdown().await?;
    drop(opened);
    let opened = start(&both).await?;
    let unready = json!({"actor":"a","component_id":"relay","op_id":"early","input":{}});
    http(
        &opened,
        TURN,
        unready.clone(),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
    let mut deploy = request(&relay, None);
    deploy["component_id"] = json!("relay");
    let deployed = http(&opened, DEPLOY, deploy, StatusCode::OK).await;
    assert_eq!(deployed["component_id"], "relay");
    commit(&opened, 2, json!({"release":"v1","prior":"v1"})).await?;
    activate(&opened, &v2, Some(&v1), "normal").await;
    let send = json!({"actor":"a","component_id":"relay","op_id":"send","input":{"to":"b"}});
    http(&opened, TURN, send, StatusCode::OK).await;
    // An actor stays with the component that created it.
    for (actor, component) in [("a", "test"), ("actor", "relay")] {
        let wrong = json!({"actor":actor,"component_id":component,"op_id":"wrong","input":{}});
        let refused = http(&opened, TURN, wrong, StatusCode::CONFLICT).await;
        assert_eq!(refused, json!({"error":"target_mismatch"}));
    }
    for (op_id, kind) in [("matrix.message.1.1", "x"), ("mine", "matrix.message")] {
        let forged =
            json!({"actor":"a","component_id":"relay","op_id":op_id,"input":{"type":kind}});
        http(&opened, TURN, forged, StatusCode::BAD_REQUEST).await;
    }
    for actor in ["matrix.core", "matrix.core/4/test/home", "matrix.other"] {
        let forged = json!({"actor":actor,"component_id":"relay","op_id":"mine","input":{}});
        http(&opened, TURN, forged, StatusCode::BAD_REQUEST).await;
    }
    opened.shutdown().await?;
    drop(opened);

    // Both releases come back, and the queue with them.
    let opened = start(&both).await?;
    let diag = http(&opened, DIAGNOSTICS, Value::Null, StatusCode::OK).await;
    assert_eq!(diag["active_generation"], v2["generation_id"]);
    assert_eq!(
        diag["components"][1]["active_generation"],
        relay["generation_id"]
    );
    assert_eq!(diag["pending_deliveries"], 2);
    let (stop, stopped) = tokio::sync::watch::channel(false);
    opened
        .service
        .start_actors(Default::default(), stopped)
        .await;
    let delivered = async {
        while opened.service.local_state("b").await?.is_none()
            || opened.service.local_state("a").await? != Some(json!(["start", "tick"]))
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        anyhow::Ok(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), delivered).await??;
    stop.send_replace(true);
    assert_eq!(
        opened.service.local_state("b").await?,
        Some(json!(["hello"]))
    );
    commit(&opened, 3, json!({"release":"v2","prior":"v1"})).await?;
    let listed = app(opened.service.clone())
        .oneshot(Request::get("/api/home-admission/v1/deliveries").body(Body::empty())?)
        .await?;
    assert_eq!(listed.status(), StatusCode::OK);
    let listed = axum::body::to_bytes(listed.into_body(), 4096).await?;
    let listed: Value = serde_json::from_slice(&listed)?;
    assert_eq!(
        listed,
        json!({"parked": [], "effects": [], "held": [], "untold": []})
    );
    let missing = json!({"id":1,"action":"retry"});
    let path = "/api/home-admission/v1/deliveries";
    http(&opened, path, missing, StatusCode::NOT_FOUND).await;
    let release = json!({"id":1,"action":"release"});
    http(&opened, path, release, StatusCode::NOT_FOUND).await;
    let effect = json!({"effect":"one","action":"release"});
    http(&opened, path, effect, StatusCode::NOT_FOUND).await;
    for unclear in [
        json!({"action":"release"}),
        json!({"effect":"one","action":"retry"}),
        json!({"id":1,"effect":"one","action":"release"}),
    ] {
        http(&opened, path, unclear, StatusCode::BAD_REQUEST).await;
    }
    opened.shutdown().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_supervisor_pack_deploys_as_second_component_and_survives_restart() -> Result<()> {
    use crate::server::quota_actor::COMPONENT as QUOTA_COMPONENT;
    use crate::server::session_supervisor::COMPONENT as SUPERVISOR_COMPONENT;
    let tmp = tempfile::tempdir()?;
    let mut quota_pack: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/actor-sdk-v1/provider-packs/quota-hold.pack.json"
    ))?;
    quota_pack["host_id"] = json!("home");
    let mut sup_pack: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/actor-sdk-v1/session-supervisor-pack/session-supervisor.pack.json"
    ))?;
    assert_eq!(sup_pack["component_id"], SUPERVISOR_COMPONENT);
    sup_pack["host_id"] = json!("home");
    let sup_digest = hex_sha256(sup_pack.to_string().as_bytes());

    let mut cfg: Value = serde_json::from_slice(&settings(tmp.path(), &[&quota_pack]))?;
    cfg["pack_runtime"]["component_id"] = json!(QUOTA_COMPONENT);
    cfg["pack_runtime"]["components"] = json!([{
        "component_id": SUPERVISOR_COMPONENT,
        "max_memory_mb": 64,
        "first_party_digests": [sup_digest],
    }]);
    let bytes = serde_json::to_vec(&cfg)?;

    let opened = start(&bytes).await?;
    http(&opened, DEPLOY, request(&quota_pack, None), StatusCode::OK).await;
    let mut sup_deploy = request(&sup_pack, None);
    sup_deploy["component_id"] = json!(SUPERVISOR_COMPONENT);
    let deployed = http(&opened, DEPLOY, sup_deploy, StatusCode::OK).await;
    assert_eq!(deployed["component_id"], SUPERVISOR_COMPONENT);
    assert!(opened.service.runs_component(SUPERVISOR_COMPONENT).await);

    let now = 1_700_000_000_000i64;
    let reset = now + 3_600_000;
    let snap = json!({
        "type": "observe",
        "sessionId": "s1",
        "incarnation": 1_699_000_000_000i64,
        "clearGen": 0,
        "sessionRev": 1,
        "accountControlRev": 1,
        "nowMs": now,
        "isReplay": false,
        "hasWaitingWork": true,
        "quotaHold": {
            "status": "confirmed",
            "accountId": "acct-1",
            "providerId": "antigravity",
            "quotaGroup": "gemini",
            "causeId": "acct:acct-1:gemini",
            "causeEpoch": format!("until:{reset}"),
            "reason": "Gemini quota hold active",
            "resetAtMs": reset,
            "observedAtMs": now
        },
        "watchedChildren": [],
        "usableAgents": [{"agentId": "ag-1", "name": "Codex", "providerId": "codex", "accountId": "acct-2"}]
    });
    opened
        .service
        .component_turn(SUPERVISOR_COMPONENT, "supervisor:s1", "obs-1", snap.clone())
        .await?;
    let state = opened.service.local_state("supervisor:s1").await?.unwrap();
    assert_eq!(state["notice"]["caseKind"], "session_quota_hold");
    assert_eq!(state["pendingNotifications"].as_array().unwrap().len(), 1);

    // Wrong sessionId is rejected cleanly by the Pack.
    let mut wrong = snap.clone();
    wrong["sessionId"] = json!("s2");
    assert!(
        opened
            .service
            .component_turn(SUPERVISOR_COMPONENT, "supervisor:s1", "obs-bad", wrong)
            .await
            .is_err()
    );
    opened.shutdown().await?;
    drop(opened);

    // Restart preserves notifiedCauses so replay/re-observe never notifies again.
    let opened = start(&bytes).await?;
    let restored = opened.service.local_state("supervisor:s1").await?.unwrap();
    assert_eq!(restored["notice"]["caseKind"], "session_quota_hold");
    let mut after_restart = snap;
    after_restart["sessionRev"] = json!(2);
    opened
        .service
        .component_turn(
            SUPERVISOR_COMPONENT,
            "supervisor:s1",
            "obs-2",
            after_restart,
        )
        .await?;
    let state2 = opened.service.local_state("supervisor:s1").await?.unwrap();
    assert_eq!(state2["pendingNotifications"].as_array().unwrap().len(), 0);
    opened.shutdown().await
}

#[path = "swarm_pack_tests.rs"]
mod swarm_pack_tests;

#[path = "automation_pack_tests.rs"]
pub(crate) mod automation_pack_tests;
