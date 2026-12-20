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
use tempfile::TempDir;
use tower::ServiceExt;

const STATUS: &str = "status";
const SESSIONS: &str = "sessions";
const REVOKE: &str = "netmap/revocations";

#[derive(Default)]
struct Host {
    // The test transport recognizes only exact envelopes registered out of band.
    signed: Mutex<Vec<Vec<u8>>>,
    disconnected: Mutex<Vec<String>>,
    fail_write: std::sync::atomic::AtomicBool,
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

    fn persist_floors(&self, _: &NetmapFloorState) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.fail_write.load(std::sync::atomic::Ordering::Relaxed),
            "private storage details"
        );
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
        .method(if path == STATUS { "GET" } else { "POST" })
        .uri(format!("/api/home-admission/v1/{path}"))
        .header("X-Forwarded-For", "127.0.0.1")
        .header("X-Peer-Node-Id", "phone")
        .header(header::CONTENT_TYPE, mime);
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
    for path in [STATUS, SESSIONS, REVOKE] {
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
    host.fail_write
        .store(true, std::sync::atomic::Ordering::Relaxed);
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
    host.fail_write
        .store(false, std::sync::atomic::Ordering::Relaxed);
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
