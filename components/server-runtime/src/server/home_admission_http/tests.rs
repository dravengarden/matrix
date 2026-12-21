// Reuse the core's owner-signed identities and signed endpoint hints.
mod fixtures {
    include!("../../home_admission/tests/fixtures.rs");
}

use super::*;
use crate::home_admission::NodeRole;
use StatusCode as Code;
use VerifiedHomeAdmissionOrigin::{LocalLoopback, RemotePeer};
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use matrix_server_auth::netmap::NodeRevocation;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use tempfile::TempDir;
use tower::ServiceExt;

#[path = "vertical_tests.rs"]
mod vertical_tests;

const STATUS: &str = "status";
const SESSIONS: &str = "sessions";
const REVOKE: &str = "netmap/revocations";

#[derive(Default)]
struct Host {
    // The test transport recognizes only exact envelopes registered out of band.
    signed: Mutex<Vec<Vec<u8>>>,
    disconnected: Mutex<Vec<String>>,
    fail_write: std::sync::atomic::AtomicBool,
    now: AtomicI64,
    persisted: Mutex<NetmapFloorState>,
}

impl Host {
    fn signed(&self, map: Netmap) -> Value {
        let mut signed = self.signed.lock();
        signed.push(serde_json::to_vec(&map).unwrap());
        json!({"netmap": map, "signature": [signed.len() - 1]})
    }
}

impl HomeAdmissionHost for Host {
    fn verify_signature(&self, map: &Netmap, signature: &[u8]) -> bool {
        matches!(signature, [i] if self.signed.lock().get(*i as usize) == Some(&serde_json::to_vec(map).unwrap()))
    }

    fn persist_floors(&self, floors: &NetmapFloorState) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.fail_write.load(Ordering::Relaxed),
            "private storage details"
        );
        self.persisted.lock().clone_from(floors);
        Ok(())
    }

    fn disconnect(&self, revoked: &[String]) {
        self.disconnected.lock().extend_from_slice(revoked);
    }
}

async fn setup() -> (Router, Arc<Host>, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let host = Arc::new(Host::default());
    let hooks = host.clone();
    let service = tokio::task::spawn_blocking(move || {
        HomeAdmissionHttpService::open_blocking(
            HomeAdmissionConfig {
                home_id: "local".into(),
                role: NodeRole::SessionHome,
                daily_budget_cap_minor: 10,
                wal_cap_frames: 1024,
            },
            &path,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
            fixtures::pins(),
            NetmapFloorState::default(),
            hooks,
        )
        .unwrap()
    })
    .await
    .unwrap();
    let clock = host.clone();
    host.now.store(fixtures::home_now(), Ordering::Relaxed);
    service.home.lock().await.clock = Box::new(move || clock.now.load(Ordering::Relaxed));
    (routes().layer(Extension(Arc::new(service))), host, dir)
}

fn peer(id: &str, generation: u64) -> VerifiedHomeAdmissionOrigin {
    RemotePeer {
        peer_node_id: id.into(),
        presentation_generation: generation,
    }
}

fn payload(id: &str) -> Value {
    json!({
        "create_request_id": id, "actor_id": id, "workspace": "project",
        "day_key": "today", "budget_minor": 6, "created_at_ms": fixtures::home_now(),
    })
}

async fn send(
    app: &Router,
    path: &str,
    origin: Option<VerifiedHomeAdmissionOrigin>,
    mime: &str,
    body: Value,
    expected: Code,
) -> Value {
    let mut request = Request::builder()
        .method(if matches!(path, STATUS | "diagnostics") {
            "GET"
        } else {
            "POST"
        })
        .uri(if path.starts_with("/") {
            path.to_owned()
        } else {
            format!("/api/home-admission/v1/{path}")
        })
        .extension(axum::extract::ConnectInfo(
            "127.0.0.1:3333".parse::<std::net::SocketAddr>().unwrap(),
        ))
        .header("X-Peer-Node-Id", "phone")
        .header(header::CONTENT_TYPE, mime);
    if !matches!(origin, Some(LocalLoopback)) {
        request = request
            .header("X-Forwarded-For", "127.0.0.1")
            .header("X-Forwarded-Proto", "https");
    }
    if let Some(origin) = origin {
        request = request.extension(origin);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let code = response.status();
    let bytes = to_bytes(response.into_body(), 65536).await.unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(code, expected, "{path} {value}");
    value
}

async fn call(
    app: &Router,
    path: &str,
    origin: VerifiedHomeAdmissionOrigin,
    body: Value,
    expected: Code,
) -> Value {
    send(app, path, Some(origin), "application/json", body, expected).await
}

#[tokio::test]
async fn disabled_and_unauthenticated_precede_body_and_ignore_forwarded_headers() {
    let (app, _, _dir) = setup().await;
    for path in [STATUS, SESSIONS, REVOKE, "diagnostics", "actors/turn"] {
        assert_eq!(
            send(
                &routes(),
                path,
                None,
                "text/plain",
                Value::Null,
                Code::SERVICE_UNAVAILABLE
            )
            .await,
            json!({"error":"home_admission_disabled"})
        );
        send(
            &app,
            path,
            None,
            "text/plain",
            Value::Null,
            Code::UNAUTHORIZED,
        )
        .await;
    }
}

#[tokio::test]
async fn local_retry_conflict_and_budget() {
    let (app, _, _dir) = setup().await;
    let mut body = payload("first");
    let mut receipt = call(&app, SESSIONS, LocalLoopback, body.clone(), Code::CREATED).await;
    assert_eq!(receipt["replayed"], false);
    assert_eq!(receipt["op_id"], "session-create:first");
    receipt["replayed"] = json!(true);
    assert_eq!(
        call(&app, SESSIONS, LocalLoopback, body.clone(), Code::OK).await,
        receipt
    );
    body["workspace"] = json!("elsewhere");
    call(&app, SESSIONS, LocalLoopback, body, Code::CONFLICT).await;
    call(
        &app,
        SESSIONS,
        LocalLoopback,
        payload("second"),
        Code::TOO_MANY_REQUESTS,
    )
    .await;
}

#[tokio::test]
async fn rejects_invalid_or_oversized_bodies() {
    let (app, host, _dir) = setup().await;
    let mut body = payload("first");
    send(
        &app,
        SESSIONS,
        Some(LocalLoopback),
        "text/plain",
        body.clone(),
        Code::BAD_REQUEST,
    )
    .await;
    body["workspace"] = json!("a".repeat(65536));
    call(&app, SESSIONS, LocalLoopback, body, Code::BAD_REQUEST).await;
    let mut unknown = payload("first");
    unknown["origin"] = json!("local");
    call(&app, SESSIONS, LocalLoopback, unknown, Code::BAD_REQUEST).await;
    let mut update = host.signed(fixtures::map(1));
    update["netmap"]["extra"] = json!(true);
    call(&app, REVOKE, LocalLoopback, update, Code::BAD_REQUEST).await;
    let mut future = payload("future");
    future["created_at_ms"] = json!(i64::MAX);
    call(&app, SESSIONS, LocalLoopback, future, Code::BAD_REQUEST).await;
}

#[tokio::test]
async fn fresh_remote_checks_generation_and_role_and_stale_map_fences_replays() {
    let (app, host, _dir) = setup().await;
    call(
        &app,
        REVOKE,
        LocalLoopback,
        host.signed(fixtures::map(1)),
        Code::OK,
    )
    .await;
    for origin in [peer("worker", 1), peer("phone", 2), peer("missing", 1)] {
        call(&app, SESSIONS, origin, payload("first"), Code::FORBIDDEN).await;
    }
    call(
        &app,
        SESSIONS,
        peer("phone", 3),
        payload("first"),
        Code::CREATED,
    )
    .await;
    let mut stale = fixtures::map(2);
    stale.not_after_ms = fixtures::home_now() - fixtures::DAY;
    call(&app, REVOKE, LocalLoopback, host.signed(stale), Code::OK).await;
    call(
        &app,
        SESSIONS,
        peer("phone", 3),
        payload("first"),
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
    assert_eq!(
        call(&app, STATUS, LocalLoopback, Value::Null, Code::OK).await["netmap_fresh"],
        false
    );
    call(&app, SESSIONS, LocalLoopback, payload("first"), Code::OK).await;
}

fn revocation() -> Netmap {
    let mut update = fixtures::map(2);
    update.revocations.push(NodeRevocation {
        node_id: "phone".into(),
        revoked_generation: 3,
    });
    update
}

#[tokio::test]
async fn only_authenticated_local_updates_disconnect_and_status_is_redacted() {
    let (app, host, _dir) = setup().await;
    call(
        &app,
        REVOKE,
        LocalLoopback,
        host.signed(fixtures::map(1)),
        Code::OK,
    )
    .await;
    let update = host.signed(revocation());
    for origin in [peer("phone", 3), peer("worker", 1)] {
        call(&app, REVOKE, origin, update.clone(), Code::FORBIDDEN).await;
    }
    let mut forged = update.clone();
    forged["netmap"]["seq"] = json!(3);
    call(&app, REVOKE, LocalLoopback, forged, Code::FORBIDDEN).await;
    assert!(host.disconnected.lock().is_empty());
    call(
        &app,
        SESSIONS,
        peer("phone", 3),
        payload("first"),
        Code::CREATED,
    )
    .await;
    assert_eq!(
        call(&app, REVOKE, LocalLoopback, update, Code::OK).await,
        json!({"disconnected":["phone"]})
    );
    assert_eq!(*host.disconnected.lock(), ["phone"]);
    call(
        &app,
        SESSIONS,
        peer("phone", 3),
        payload("first"),
        Code::FORBIDDEN,
    )
    .await;
    call(&app, STATUS, peer("phone", 3), Value::Null, Code::FORBIDDEN).await;
    assert_eq!(
        call(&app, STATUS, LocalLoopback, Value::Null, Code::OK).await,
        json!({
            "home_id":"local", "role":"home", "netmap_generation":2, "netmap_fresh":true,
            "revoked_floors":{"phone":3}, "daily_budget_cap_minor":10
        })
    );
}

#[tokio::test]
async fn failed_floor_write_is_redacted_fences_access_and_preserves_disconnect() {
    let (app, host, _dir) = setup().await;
    call(
        &app,
        REVOKE,
        LocalLoopback,
        host.signed(fixtures::map(1)),
        Code::OK,
    )
    .await;
    let update = host.signed(revocation());
    host.fail_write.store(true, Ordering::Relaxed);
    assert_eq!(
        call(
            &app,
            REVOKE,
            LocalLoopback,
            update.clone(),
            Code::SERVICE_UNAVAILABLE
        )
        .await,
        json!({"error":"home_unavailable"})
    );
    host.fail_write.store(false, Ordering::Relaxed);
    call(
        &app,
        SESSIONS,
        peer("phone", 3),
        payload("first"),
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
    assert_eq!(
        call(&app, REVOKE, LocalLoopback, update, Code::OK).await,
        json!({"disconnected":["phone"]})
    );
}

#[tokio::test]
async fn remote_status_checks_membership_role_generation_and_persisted_expiry() {
    let (app, host, _dir) = setup().await;
    let map = fixtures::map(1);
    let expiry = map.not_after_ms;
    call(&app, REVOKE, LocalLoopback, host.signed(map), Code::OK).await;
    for origin in [
        peer("missing", 1),
        peer("worker", 1),
        peer("phone", 2),
        peer("phone", 4),
    ] {
        call(&app, STATUS, origin, Value::Null, Code::FORBIDDEN).await;
    }
    host.now.store(expiry, Ordering::Relaxed);
    call(&app, STATUS, peer("phone", 3), Value::Null, Code::OK).await;
    host.now.store(expiry + 1, Ordering::Relaxed);
    call(
        &app,
        STATUS,
        peer("phone", 3),
        Value::Null,
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
    assert_eq!(host.persisted.lock().highest_observed_ms, expiry + 1);
    host.now.store(expiry - 1, Ordering::Relaxed);
    call(
        &app,
        STATUS,
        peer("phone", 3),
        Value::Null,
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
    assert_eq!(
        call(&app, STATUS, LocalLoopback, Value::Null, Code::OK).await["netmap_fresh"],
        false
    );
}

#[tokio::test]
async fn remote_status_fences_cache_after_clock_floor_write_failure() {
    let (app, host, _dir) = setup().await;
    call(
        &app,
        REVOKE,
        LocalLoopback,
        host.signed(fixtures::map(1)),
        Code::OK,
    )
    .await;
    host.now.fetch_add(1, Ordering::Relaxed);
    host.fail_write.store(true, Ordering::Relaxed);
    call(
        &app,
        STATUS,
        peer("phone", 3),
        Value::Null,
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
    host.fail_write.store(false, Ordering::Relaxed);
    call(
        &app,
        STATUS,
        peer("phone", 3),
        Value::Null,
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
}

#[tokio::test]
async fn rollback_and_equivocation_are_conflicts_and_leave_the_live_map_intact() {
    let (app, host, _dir) = setup().await;
    let accepted = host.signed(fixtures::map(2));
    call(&app, REVOKE, LocalLoopback, accepted.clone(), Code::OK).await;
    for conflicting in [fixtures::map(1), revocation()] {
        assert_eq!(
            call(
                &app,
                REVOKE,
                LocalLoopback,
                host.signed(conflicting),
                Code::CONFLICT
            )
            .await,
            json!({"error":"netmap_conflict"})
        );
    }
    assert!(host.disconnected.lock().is_empty());
    call(&app, STATUS, peer("phone", 3), Value::Null, Code::OK).await;
    call(&app, REVOKE, LocalLoopback, accepted, Code::OK).await;
}

#[tokio::test]
async fn secure_transport_only_exempts_direct_loopback_from_https() {
    use crate::{server::secure_transport, store::Store};
    use axum::{extract::ConnectInfo, middleware};
    use std::net::SocketAddr;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    let transport =
        secure_transport::SecureTransport::new(store, vec!["https://example.com".into()]).unwrap();
    let app: Router = routes().layer(middleware::from_fn_with_state(
        Arc::new(transport),
        secure_transport::enforce,
    ));
    for (peer, forwarded, expected) in [
        ("127.0.0.1:3333", None, Code::SERVICE_UNAVAILABLE),
        ("[::1]:3333", None, Code::SERVICE_UNAVAILABLE),
        ("192.0.2.1:3333", None, Code::UPGRADE_REQUIRED),
        (
            "127.0.0.1:3333",
            Some("x-forwarded-for"),
            Code::UPGRADE_REQUIRED,
        ),
        ("127.0.0.1:3333", Some("forwarded"), Code::UPGRADE_REQUIRED),
    ] {
        let mut request = Request::builder()
            .uri("/api/home-admission/v1/status")
            .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        if let Some(name) = forwarded {
            request = request.header(name, "192.0.2.1");
            if name == "forwarded" {
                // Even a device bearer must not make a forwarded request internal.
                let prefix = crate::client_auth::ACCESS_TOKEN_PREFIX;
                request = request.header(header::AUTHORIZATION, format!("Bearer {prefix}fixture"));
            }
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{peer} {forwarded:?}");
        if expected == Code::SERVICE_UNAVAILABLE {
            let body = to_bytes(response.into_body(), 1024).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"error":"home_admission_disabled"})
            );
        }
    }
}

use crate::actor_runtime::tests as runtime;

async fn active_home() -> anyhow::Result<(Router, Arc<runtime::Host>, Arc<Host>, TempDir)> {
    use crate::{actor_ledger::HomeWriter, actor_runtime::TurnAdmission};
    let dir = tempfile::tempdir()?;
    let hooks = Arc::new(Host::default());
    let storage = hooks.clone();
    let admission = TurnAdmission::new(
        "example.com",
        "https://example.com",
        vec![runtime::fixtures::owner_key()],
        NetmapFloorState::default(),
        move |next| storage.persist_floors(next),
    )?;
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
    let runtime = Arc::new(runtime::start_admitted(writer, admission).await?);
    let service = HomeAdmissionHttpService::from_actor_host(
        runtime.clone(),
        HomeAdmissionConfig {
            home_id: "local".into(),
            role: NodeRole::SessionHome,
            daily_budget_cap_minor: 10,
            wal_cap_frames: 1024,
        },
        hooks.clone(),
    )?;
    let app = routes().layer(Extension(Arc::new(service)));
    Ok((app, runtime, hooks, dir))
}

#[tokio::test]
async fn turn_scope_is_the_configured_home_even_when_omitted() -> anyhow::Result<()> {
    let (app, runtime, _, _dir) = active_home().await?;
    let path = "/v1/home/actors/turn";
    let mut body = json!({
        "actor":"new", "owner_scope":"foreign", "op_id":"create",
        "input": runtime::request(0, "new", "create", 0).input,
    });
    assert_eq!(
        call(&app, path, LocalLoopback, body.clone(), Code::FORBIDDEN).await,
        json!({"error":"scope_mismatch"})
    );
    assert_eq!(runtime.scalar("SELECT count(*) FROM actors"), 0);
    assert_eq!(runtime.scalar("SELECT count(*) FROM seen_ops"), 0);
    body.as_object_mut().unwrap().remove("owner_scope");
    let mut receipt = call(&app, path, LocalLoopback, body.clone(), Code::OK).await;
    assert_eq!(receipt["replayed"], false);
    assert_eq!(
        runtime.scalar("SELECT count(*) FROM actors WHERE actor='new' AND owner_scope='local'"),
        1
    );
    body["owner_scope"] = json!("local");
    receipt["replayed"] = json!(true);
    assert_eq!(
        call(&app, path, LocalLoopback, body, Code::OK).await,
        receipt
    );
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn turn_refusals_distinguish_conflicts_budget_and_pack_output() -> anyhow::Result<()> {
    let (app, runtime, _, _dir) = active_home().await?;
    let path = "actors/turn";
    let request = |op: &str, revision| {
        json!({
            "actor":"first", "op_id":op,
            "input":runtime::request(0, "first", op, revision).input,
        })
    };
    let mut changed = request("create", 0);
    call(&app, path, LocalLoopback, changed.clone(), Code::OK).await;
    changed["input"]["state"] = json!({"value":2});
    let mut malformed = request("malformed", 1);
    malformed["input"] = json!({"unexpected":"private"});
    let mut expensive = request("expensive", 1);
    expensive["input"]["effects"] =
        json!([{"effectId":"send","class":"idempotent","payload":"external"}]);
    expensive["input"]["reservations"] = json!([{"effectId":"send","reservedMinor":11}]);

    // Seed an actor owned by another scope through the runtime itself.
    let foreign = runtime::request(runtime.diagnostics()?.epoch, "other", "seed", 0);
    runtime.turn(&foreign).await?;
    let unavailable = json!({"actor":"other","op_id":"read","input":{}});
    for (body, code, reason) in [
        (changed, Code::CONFLICT, "operation_conflict"),
        (request("stale", 0), Code::CONFLICT, "stale_revision"),
        (malformed, Code::BAD_GATEWAY, "invalid_pack_output"),
        (expensive, Code::TOO_MANY_REQUESTS, "budget_exhausted"),
        (unavailable, Code::CONFLICT, "actor_unavailable"),
    ] {
        assert_eq!(
            call(&app, path, LocalLoopback, body, code).await,
            json!({"error":reason})
        );
    }
    assert_eq!(
        runtime.scalar("SELECT revision FROM actors WHERE actor='first'"),
        1
    );
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn actor_turn_commits_replays_and_allows_concurrent_fencing() -> anyhow::Result<()> {
    use std::time::Duration;
    let (app, runtime, hooks, _dir) = active_home().await?;
    let phone = peer("phone", 3);
    let request = |op: &str, revision| {
        json!({
            "actor":"first", "owner_scope":"local", "op_id":op, "priority":"foreground",
            "input": runtime::request(0, "first", op, revision).input,
        })
    };
    let body = request("test-op", 1);
    let turn = "/v1/home/actors/turn";
    for path in ["diagnostics", turn] {
        call(&app, path, phone.clone(), body.clone(), Code::FORBIDDEN).await;
    }
    call(
        &app,
        REVOKE,
        LocalLoopback,
        hooks.signed(fixtures::map(1)),
        Code::OK,
    )
    .await;
    call(
        &app,
        SESSIONS,
        phone.clone(),
        payload("first"),
        Code::CREATED,
    )
    .await;
    for key in ["origin", "home_epoch", "created_at_ms"] {
        let mut invalid = body.clone();
        invalid[key] = json!(1);
        call(&app, turn, phone.clone(), invalid, Code::BAD_REQUEST).await;
    }
    let mut first = call(&app, turn, phone.clone(), body.clone(), Code::OK).await;
    let receipt = runtime.scalar("SELECT receipt FROM seen_ops WHERE op_id='test-op'");
    assert_eq!(
        first,
        json!({"actor_id":"first", "op_id":"test-op", "receipt_id":receipt, "revision":2, "replayed":false})
    );
    first["replayed"] = json!(true);
    assert_eq!(
        call(&app, "actors/turn", phone.clone(), body.clone(), Code::OK).await,
        first
    );
    assert_eq!(
        runtime.scalar("SELECT revision FROM actors WHERE actor='first'"),
        2
    );

    // The mock executor pauses this operation until its future is dropped.
    {
        let pending = call(
            &app,
            turn,
            phone.clone(),
            request("pause-turn", 2),
            Code::OK,
        );
        tokio::pin!(pending);
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                _ = &mut pending => panic!("paused turn completed"),
                _ = async {
                    while runtime.diagnostics().unwrap().in_flight == 0 {
                        tokio::task::yield_now().await;
                    }
                    let d = call(&app, "diagnostics", phone.clone(), Value::Null, Code::OK).await;
                    assert_eq!(d["in_flight"], 1);
                    call(&app, REVOKE, LocalLoopback, hooks.signed(revocation()), Code::OK).await;
                } => {}
            }
        })
        .await?;
    }
    for path in ["diagnostics", turn] {
        call(&app, path, phone.clone(), body.clone(), Code::FORBIDDEN).await;
    }
    runtime.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn standalone_has_no_pack_or_runtime_diagnostics() {
    let (app, _, _dir) = setup().await;
    call(
        &app,
        "diagnostics",
        LocalLoopback,
        Value::Null,
        Code::SERVICE_UNAVAILABLE,
    )
    .await;
    let body = json!({"actor":"a","owner_scope":"local","op_id":"op","input":{}});
    assert_eq!(
        call(
            &app,
            "actors/turn",
            LocalLoopback,
            body,
            Code::SERVICE_UNAVAILABLE
        )
        .await,
        json!({"error":"pack_unavailable"})
    );
}
